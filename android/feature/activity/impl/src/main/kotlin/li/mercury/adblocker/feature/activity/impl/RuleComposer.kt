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

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.repository.RulesRepository
import li.mercury.adblocker.core.model.RequestEvent

internal sealed interface DraftAction {
    data object Open : DraftAction
    data object Close : DraftAction
    data object Test : DraftAction
    data object Save : DraftAction
    data class Decision(val allow: Boolean) : DraftAction
    data class Audience(val value: RuleAudience) : DraftAction
    data class Path(val enabled: Boolean) : DraftAction
    data class Parameter(val pair: String) : DraftAction
}

/** Owned by a single request detail. No traffic or draft is saved in navigation state. */
internal class RuleComposer(
    private val scope: CoroutineScope,
    private val rules: RulesRepository,
    private val request: RequestEvent,
    private val onAdded: (String) -> Unit,
) {
    private val current = MutableStateFlow<GuidedRule?>(null)
    val draft: StateFlow<GuidedRule?> = current.asStateFlow()
    private var preview: Job? = null

    fun dispatch(action: DraftAction) {
        val old = current.value
        if (old == null) {
            if (action == DraftAction.Open) current.value = GuidedRule.from(request)
            return
        }
        if (old.saving) return
        when (action) {
            DraftAction.Open -> Unit

            DraftAction.Close -> {
                current.value = null
                preview?.cancel()
            }

            DraftAction.Test -> test(old)

            DraftAction.Save -> save(old)

            is DraftAction.Decision -> change(old.copy(allow = action.allow))

            is DraftAction.Audience -> if (old.app != null || action.value == RuleAudience.All) change(old.copy(audience = action.value))

            is DraftAction.Path -> if (!action.enabled || old.target != null) change(old.copy(usePath = action.enabled, pairs = if (action.enabled) old.pairs else emptySet()))

            is DraftAction.Parameter -> toggle(old, action.pair)
        }
    }

    private fun toggle(old: GuidedRule, pair: String) {
        if (!old.usePath || old.target?.pairs?.contains(pair) != true) return
        when {
            pair in old.pairs -> change(old.copy(pairs = old.pairs - pair))
            old.pairs.size < MAX_SELECTED_PAIRS -> change(old.copy(pairs = old.pairs + pair))
        }
    }

    private fun change(next: GuidedRule) {
        if (next == current.value) return
        preview?.cancel()
        current.value = next.copy(test = RuleTest.Ready)
    }

    private fun test(old: GuidedRule) {
        if (old.test == RuleTest.Testing) return
        val line = old.line() ?: return
        val trial = if (old.usePath) {
            request.copy(host = old.host)
        } else {
            request.copy(host = old.host, url = null, method = null, page = null, kind = null)
        }
        val pending = old.copy(test = RuleTest.Testing)
        current.value = pending
        preview = scope.launch {
            val result = suspendRunCatching { rules.previewRule(line, trial) }
            // An identical draft may have been reopened during a slow service call.
            if (current.value !== pending) return@launch
            val outcome = when (result.getOrNull()) {
                true -> RuleTest.Matched
                false -> RuleTest.Miss
                null -> RuleTest.Failed
            }
            current.value = old.copy(test = outcome)
        }
    }

    private fun save(old: GuidedRule) {
        if (!old.canSave) return
        val line = old.line() ?: return
        current.value = old.copy(test = RuleTest.Saving)
        scope.launch {
            val result = suspendRunCatching("save guided rule") { rules.addRule(line) }
            when (result.getOrNull()) {
                true -> {
                    current.value = null
                    onAdded(line)
                }

                false -> current.value = old.copy(test = RuleTest.Exists)

                null -> current.value = old.copy(test = RuleTest.SaveFailed)
            }
        }
    }
}
