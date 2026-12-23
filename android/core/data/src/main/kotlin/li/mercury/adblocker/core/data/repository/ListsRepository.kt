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
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.DEFAULT
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.IO
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.AbdClient
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.fixedAbdClient
import li.mercury.adblocker.core.data.transport.RootTransport
import li.mercury.adblocker.core.model.FilterList
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.ListUpdateOutcome
import li.mercury.adblocker.core.model.ListUpdateStatus
import li.mercury.adblocker.core.model.UpdateEvent
import java.io.IOException
import javax.inject.Inject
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

/** Thrown when a replacement subscription address resolves to an already-subscribed list. */
class ListAlreadySubscribedException : Exception("Subscription already exists")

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
     * Replaces a remote subscription address while keeping its enabled state,
     * returning the effective address stored by the engine (after any catalog
     * alias migration). Throws [ListAlreadySubscribedException] without removing
     * [oldUrl] if [newUrl] resolves to an already-subscribed list.
     */
    suspend fun replace(oldUrl: String, newUrl: String, enabled: Boolean): String {
        if (enabled) add(newUrl) else configure(mapOf(newUrl to false))
        remove(oldUrl)
        return newUrl
    }

    /**
     * Downloads every enabled list, reporting as it goes. One update runs at
     * a time in the app: a second waits for the first to end. It fails with
     * [AbdException.TimedOut] after [UPDATE_TIMEOUT].
     */
    fun update(): Flow<UpdateEvent>

    /** Downloads an enabled remote list; when [force] is false, skips if its copy is already present and healthy. */
    fun updateList(url: String, force: Boolean = false): Flow<UpdateEvent>

    /** Refreshes the root module's lists, including after cancelling a root handoff. */
    fun updateRoot(): Flow<UpdateEvent>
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
) : ListsRepository {
    @Inject
    constructor(
        @ApplicationContext context: Context,
        abd: AbdClient,
        root: RootTransport,
        changes: DataChanges,
        userData: UserDataRepository,
        @Dispatcher(IO) ioDispatcher: CoroutineDispatcher,
        @Dispatcher(DEFAULT) defaultDispatcher: CoroutineDispatcher,
        @ApplicationScope appScope: CoroutineScope,
    ) : this(abd, root.fixedAbdClient(defaultDispatcher), changes, userData, context, ioDispatcher, appScope)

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

    override suspend fun replace(oldUrl: String, newUrl: String, enabled: Boolean): String = changes.changing {
        if (!isSingleHttpsUrl(newUrl)) throw AbdException.CommandRejected("Invalid subscription address")
        try {
            abd.replaceList(oldUrl, newUrl, enabled)
        } catch (_: AbdException.SubscriptionAlreadyExists) {
            throw ListAlreadySubscribedException()
        }
    }

    override fun update(): Flow<UpdateEvent> = update(abd, rootOnly = false)

    override fun updateList(url: String, force: Boolean): Flow<UpdateEvent> = update(abd, rootOnly = false, url = url, force = force)

    override fun updateRoot(): Flow<UpdateEvent> = update(root, rootOnly = true)

    private fun update(
        client: AbdClient,
        rootOnly: Boolean,
        url: String? = null,
        force: Boolean = false,
        presetGeneration: Long? = null,
        onCleanSuccess: (suspend () -> Unit)? = null,
    ): Flow<UpdateEvent> = flow {
        lock.withLock {
            val settings = userData.userData.first()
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

                            client.lists().any { it.url == url && it.enabled && !it.isLocal && (force || it.rules == null || it.error != null) } -> client.updateList(url)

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

/** Whether [address] is a single printable-ASCII HTTPS subscription URL within the engine's limit. */
fun isSingleHttpsUrl(address: String): Boolean = address.startsWith("https://") &&
    address.length > "https://".length &&
    address.length <= MAX_SUBSCRIPTION_URL_LENGTH &&
    address.all { it in '\u0021'..'\u007E' }

private const val MAX_SUBSCRIPTION_URL_LENGTH = 1024

internal fun queryDisplayName(context: Context, uri: Uri): String? = context.contentResolver
    .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
    ?.use { cursor ->
        if (cursor.moveToFirst()) cursor.getString(0)?.takeIf { it.isNotBlank() } else null
    }
