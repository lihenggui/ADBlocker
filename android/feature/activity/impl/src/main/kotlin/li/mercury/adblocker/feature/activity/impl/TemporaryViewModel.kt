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

package li.mercury.adblocker.feature.activity.impl

import android.os.SystemClock
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import li.mercury.adblocker.core.common.result.launchCatching
import li.mercury.adblocker.core.data.repository.RulesRepository
import li.mercury.adblocker.core.model.AppIdentity
import li.mercury.adblocker.core.model.RequestEvent
import li.mercury.adblocker.core.model.TemporaryChange
import li.mercury.adblocker.core.model.TemporaryEntry
import li.mercury.adblocker.core.model.TemporaryIssue
import li.mercury.adblocker.core.model.TemporaryMode
import javax.inject.Inject

@HiltViewModel
internal class TemporaryViewModel @Inject constructor(rules: RulesRepository) : ViewModel() {
    val controller = TemporaryController(rules, viewModelScope, SystemClock::elapsedRealtime)
}

internal data class TemporaryDraft(
    val app: AppIdentity,
    val label: String?,
    val host: String,
    val path: String?,
    val https: Boolean,
    val mode: TemporaryMode,
    val minutes: Int = 5,
) {
    fun grant() = TemporaryChange.Grant(app, host, mode, path.takeIf { mode == TemporaryMode.AllowPath }, minutes)

    companion object {
        fun from(event: RequestEvent, label: String?): TemporaryDraft? {
            if (!event.canOfferTemporary) return null
            val host = exceptionHost(event.host) ?: return null
            val path = GuidedRule.from(event)?.target?.address
            return TemporaryDraft(
                event.identity,
                label,
                host,
                path,
                event.dns == null && event.url?.startsWith("http://") != true,
                if (path != null) TemporaryMode.AllowPath else TemporaryMode.AllowHost,
            )
        }
    }
}

internal data class TemporaryPanel(
    val draft: TemporaryDraft? = null,
    val entries: List<TemporaryEntry> = emptyList(),
    val busy: Boolean = false,
    val issue: TemporaryIssue? = null,
    val unavailable: Boolean = false,
)

internal sealed interface TemporaryAction {
    data object Close : TemporaryAction
    data object Manage : TemporaryAction
    data object Apply : TemporaryAction
    data class Edit(val draft: TemporaryDraft) : TemporaryAction
    data class Revoke(val id: String) : TemporaryAction
}

/** Commands are serialized. Never publish an optimistic grant or silently retry a write. */
internal class TemporaryController(
    private val rules: RulesRepository,
    private val scope: CoroutineScope,
    private val elapsed: () -> Long,
) {
    private val mutable = MutableStateFlow<TemporaryPanel?>(null)
    val panel = mutable.asStateFlow()

    fun act(action: TemporaryAction) {
        val current = mutable.value
        if (current?.busy == true) return
        when (action) {
            TemporaryAction.Close -> mutable.value = null

            TemporaryAction.Manage -> send(TemporaryChange.List, TemporaryPanel())

            TemporaryAction.Apply -> current?.draft?.let { send(it.grant(), current) }

            is TemporaryAction.Edit -> mutable.value = TemporaryPanel(draft = action.draft)

            is TemporaryAction.Revoke -> if (current != null && current.entries.any { it.id == action.id }) {
                send(TemporaryChange.Revoke(action.id), current)
            }
        }
    }

    private fun send(command: TemporaryChange, current: TemporaryPanel) {
        mutable.value = current.copy(busy = true, issue = null, unavailable = false)
        scope.launchCatching("temporary exception", onFailure = { mutable.value = TemporaryPanel(unavailable = true) }) {
            val result = rules.temporary(command)
            mutable.value = TemporaryPanel(
                draft = current.draft.takeIf { result.issue != null },
                entries = result.entries,
                issue = result.issue,
            )
        }
    }

    // Count down only while the dialog is visible. Re-read on expiry so a renewed
    // grant with a new id cannot be mistaken for one that just ended.
    suspend fun countdown(snapshot: TemporaryPanel) {
        if (snapshot.busy || snapshot.draft != null || snapshot.entries.isEmpty()) return
        val start = elapsed()
        delay(snapshot.entries.minOf { (it.remainingMs - 1) % 60_000 + 1 })
        if (mutable.value !== snapshot) return
        val passed = elapsed() - start
        if (snapshot.entries.any { it.remainingMs <= passed }) {
            act(TemporaryAction.Manage)
        } else {
            mutable.value = snapshot.copy(entries = snapshot.entries.map { it.copy(remainingMs = it.remainingMs - passed) })
        }
    }

    fun refreshManager() {
        if (mutable.value?.let { it.draft == null && !it.unavailable } == true) act(TemporaryAction.Manage)
    }
}
