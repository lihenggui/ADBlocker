/*
 * Copyright (C) 2026 Mercury Li
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License version 3 as
 * published by the Free Software Foundation.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program. If not, see <https://www.gnu.org/licenses/>.
 */

package li.mercury.adblocker.core.data.repository

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import li.mercury.adblocker.core.common.di.ApplicationScope
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.IO
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.AbdClient
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.fixedAbdClient
import li.mercury.adblocker.core.data.transport.EngineTransport
import li.mercury.adblocker.core.data.transport.RootTransport
import li.mercury.adblocker.core.model.FilterList
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.ListUpdateOutcome
import li.mercury.adblocker.core.model.ListUpdateStatus
import li.mercury.adblocker.core.model.UpdateEvent
import java.io.IOException
import java.time.Clock
import java.time.Instant
import javax.inject.Inject
import javax.inject.Provider
import javax.inject.Singleton
import kotlin.time.Duration.Companion.minutes

/** The longest a list update may take, as long as WorkManager gives a worker. */
internal val UPDATE_TIMEOUT = 10.minutes

/** Handle to a queued or running application-scoped list update. */
class ListUpdateHandle(
    val generation: Long,
    val outcome: Deferred<ListUpdateOutcome>,
    private val onCancel: () -> Unit = {},
) {
    fun cancel() = onCancel()
}

/** The filter list subscriptions. */
interface ListsRepository {
    suspend fun lists(): List<FilterList>

    /** Whether a list update runs in the app, whoever started it: the background update, Filters, onboarding or the Overview. */
    val updating: StateFlow<Boolean>

    /** Live progress and outcome of the current or latest list update in this process. */
    val updateStatus: StateFlow<ListUpdateStatus> get() = IdleUpdateStatus

    /**
     * Queues a full list update in the application's scope so leaving the
     * current screen never interrupts it and an in-flight update with older
     * sources is followed by a fresh refresh. [onSucceeded] runs before the
     * update lock is released after a clean success; [onFailed] runs if the
     * update fails or reports list failures.
     */
    fun startUpdate(
        onSucceeded: (suspend () -> Unit)? = null,
        onFailed: (suspend () -> Unit)? = null,
    ): ListUpdateHandle = ListUpdateHandle(0L, CompletableDeferred(ListUpdateOutcome.Failed))

    suspend fun setEnabled(url: String, enabled: Boolean)

    /** Saves the displayed choices together, leaving other subscriptions in place. */
    suspend fun configure(choices: Map<String, Boolean>)

    /** Subscribes to [url] or enables it again. It is downloaded at the next update. */
    suspend fun add(url: String)

    /** Imports a local filter list file chosen by the user, returning its `local://` URL. */
    suspend fun importLocal(uri: Uri): String = ""

    suspend fun remove(url: String)

    /**
     * Downloads every enabled list, reporting as it goes. One update runs at
     * a time in the app: a second waits for the first to end. It fails with
     * [AbdException.TimedOut] after [UPDATE_TIMEOUT].
     */
    fun update(): Flow<UpdateEvent>

    /** Downloads this list if it is enabled and is still missing a local copy. */
    fun updateList(url: String): Flow<UpdateEvent>

    /** Refreshes the root module's lists, including after cancelling a root handoff. */
    fun updateRoot(): Flow<UpdateEvent>

    /** Refreshes lists bound strictly to [expectedMethod], skipping if the active method changed. */
    fun updateForMethod(expectedMethod: FilterMethod): Flow<UpdateEvent> = when (expectedMethod) {
        FilterMethod.Root -> updateRoot()
        FilterMethod.Vpn -> update()
    }
}

private val IdleUpdateStatus: StateFlow<ListUpdateStatus> = MutableStateFlow(ListUpdateStatus()).asStateFlow()

// A singleton, for the one lock: the background update, the Filters page and
// onboarding each start updates, and two abd updates at once replace each
// other's files.
@Singleton
internal class AbdListsRepository(
    private val abd: AbdClient,
    private val root: AbdClient,
    private val changes: DataChanges,
    private val userData: UserDataRepository,
    private val context: Context? = null,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val appScope: CoroutineScope = CoroutineScope(SupervisorJob() + ioDispatcher),
    private val engine: AbdClient = abd,
    private val overview: OverviewRepository? = null,
    private val clock: Provider<Clock>? = null,
) : ListsRepository {
    @Inject
    constructor(
        @ApplicationContext context: Context,
        abd: AbdClient,
        root: RootTransport,
        engine: EngineTransport,
        changes: DataChanges,
        userData: UserDataRepository,
        overview: OverviewRepository,
        clock: Provider<Clock>,
        @Dispatcher(IO) ioDispatcher: CoroutineDispatcher,
        @ApplicationScope appScope: CoroutineScope,
    ) : this(abd, root.fixedAbdClient(), changes, userData, context, ioDispatcher, appScope, engine.fixedAbdClient(), overview, clock)

    private val lock = Mutex()
    private val startLock = Any()
    private var nextGeneration = 0L
    private var inUpdate = false
    private val queuedUpdates = mutableSetOf<Long>()
    private val running = MutableStateFlow(false)
    private val status = MutableStateFlow(ListUpdateStatus())

    override val updating: StateFlow<Boolean> = running.asStateFlow()
    override val updateStatus: StateFlow<ListUpdateStatus> = status.asStateFlow()

    override fun startUpdate(
        onSucceeded: (suspend () -> Unit)?,
        onFailed: (suspend () -> Unit)?,
    ): ListUpdateHandle {
        val outcome = CompletableDeferred<ListUpdateOutcome>()
        val generation = synchronized(startLock) {
            val next = ++nextGeneration
            queuedUpdates += next
            if (!inUpdate) {
                status.value = ListUpdateStatus(generation = next, running = true)
            }
            running.value = true
            next
        }
        val job = appScope.launch(start = CoroutineStart.LAZY) {
            val result = suspendRunCatching("background list update") {
                var finished: UpdateEvent.Finished? = null
                update(
                    client = abd,
                    rootOnly = false,
                    presetGeneration = generation,
                    onCleanSuccess = onSucceeded,
                ).collect { event ->
                    if (event is UpdateEvent.Finished) finished = event
                }
                finished?.let(ListUpdateOutcome::Finished) ?: ListUpdateOutcome.Failed
            }.getOrElse { ListUpdateOutcome.Failed }
            outcome.complete(result)
            val hasFailures = result !is ListUpdateOutcome.Finished || result.event.hasFailures
            if (hasFailures) {
                suspendRunCatching("schedule list update retry") { onFailed?.invoke() }
            }
        }
        job.invokeOnCompletion {
            outcome.complete(ListUpdateOutcome.Failed)
            clearQueued(generation)
        }
        job.start()
        return ListUpdateHandle(generation, outcome) {
            job.cancel()
            outcome.complete(ListUpdateOutcome.Failed)
            clearQueued(generation)
        }
    }

    private fun clearQueued(generation: Long) {
        synchronized(startLock) {
            queuedUpdates.remove(generation)
            if (!inUpdate && queuedUpdates.isEmpty()) {
                running.value = false
                if (status.value.generation == generation && status.value.running) {
                    status.update { it.copy(running = false, outcome = it.outcome ?: ListUpdateOutcome.Failed) }
                }
            }
        }
    }

    override suspend fun lists(): List<FilterList> = abd.lists()

    override suspend fun setEnabled(url: String, enabled: Boolean) = changes.changing { abd.setListEnabled(url, enabled) }

    override suspend fun configure(choices: Map<String, Boolean>) = changes.changing { abd.configureLists(choices) }

    override suspend fun add(url: String) = changes.changing { abd.addList(url) }

    override suspend fun importLocal(uri: Uri): String {
        val ctx = context ?: throw IOException("context unavailable")
        val (name, body) = withContext(ioDispatcher) {
            val display = queryDisplayName(ctx, uri) ?: "local-list"
            val input = ctx.contentResolver.openInputStream(uri) ?: throw IOException("cannot read the file")
            val text = input.use { readLimited(it, MAX_RULES_BYTES) }.decodeToString()
            display to text
        }
        return changes.changing { abd.importLocalList(name, body) }
    }

    override suspend fun remove(url: String) = changes.changing { abd.removeList(url) }

    override fun update(): Flow<UpdateEvent> = update(abd, rootOnly = false)

    override fun updateList(url: String): Flow<UpdateEvent> = update(abd, rootOnly = false, url = url)

    override fun updateRoot(): Flow<UpdateEvent> = update(root, rootOnly = true)

    override fun updateForMethod(expectedMethod: FilterMethod): Flow<UpdateEvent> {
        val client = when (expectedMethod) {
            FilterMethod.Root -> root
            FilterMethod.Vpn -> engine
        }
        return update(client, rootOnly = expectedMethod == FilterMethod.Root, expectedMethod = expectedMethod)
    }

    private fun update(
        client: AbdClient,
        rootOnly: Boolean,
        url: String? = null,
        presetGeneration: Long? = null,
        expectedMethod: FilterMethod? = null,
        onCleanSuccess: (suspend () -> Unit)? = null,
    ): Flow<UpdateEvent> = flow {
        lock.withLock {
            val settings = userData.userData.first()
            if (expectedMethod != null && (!settings.onboardingDone || settings.method != expectedMethod || settings.rootSwitchPending || settings.rootSwitchCancelling)) {
                return@withLock
            }
            if ((rootOnly || settings.method == FilterMethod.Root) && settings.hasPendingLists) {
                throw AbdException.CommandFailed("Subscription setup is pending")
            }
            val generation = synchronized(startLock) {
                val id = presetGeneration ?: ++nextGeneration
                inUpdate = true
                running.value = true
                status.value = ListUpdateStatus(generation = id, running = true, targetUrl = url)
                id
            }
            var finished: UpdateEvent.Finished? = null
            var skippedSingle = false
            var completedCleanly = false
            try {
                changes.changing {
                    withTimeoutOrNull(UPDATE_TIMEOUT) {
                        val stream = when {
                            url == null -> client.update()

                            client.lists().any { it.url == url && it.enabled && it.rules == null } -> client.updateList(url)

                            else -> {
                                skippedSingle = true
                                null
                            }
                        }
                        if (stream != null) {
                            stream.collect { event ->
                                recordEvent(generation, event)
                                if (event is UpdateEvent.Finished) finished = event
                                emit(event)
                            }
                        }
                    } ?: throw AbdException.TimedOut()
                }
                completedCleanly = true
                val clean = finished
                if (clean != null && !clean.hasFailures) {
                    val method = expectedMethod ?: if (rootOnly) FilterMethod.Root else settings.method
                    val updatedAt = clock?.get()?.instant() ?: Instant.now()
                    overview?.recordListsUpdated(method, updatedAt)
                    suspendRunCatching("cancel pending list update") { onCleanSuccess?.invoke() }
                }
            } finally {
                synchronized(startLock) {
                    inUpdate = false
                    queuedUpdates.remove(generation)
                    running.value = queuedUpdates.isNotEmpty()
                    status.update { current ->
                        if (current.generation != generation) {
                            current
                        } else if (skippedSingle) {
                            current.copy(running = false)
                        } else {
                            val outcome = if (completedCleanly && finished != null) {
                                ListUpdateOutcome.Finished(finished)
                            } else {
                                ListUpdateOutcome.Failed
                            }
                            current.copy(running = false, outcome = outcome)
                        }
                    }
                }
            }
        }
    }

    private fun recordEvent(generation: Long, event: UpdateEvent) {
        status.update { current ->
            if (current.generation != generation) return@update current
            when (event) {
                is UpdateEvent.Started -> current.copy(total = event.lists)
                is UpdateEvent.ListProgress -> current.copy(lists = current.lists + (event.url to event.state))
                is UpdateEvent.Finished -> current
            }
        }
    }
}

internal fun queryDisplayName(context: Context, uri: Uri): String? = context.contentResolver
    .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
    ?.use { cursor ->
        if (cursor.moveToFirst()) cursor.getString(0)?.takeIf { it.isNotBlank() } else null
    }
