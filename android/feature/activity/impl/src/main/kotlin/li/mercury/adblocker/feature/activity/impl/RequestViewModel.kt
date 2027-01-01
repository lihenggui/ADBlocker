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

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.assisted.Assisted
import dagger.assisted.AssistedFactory
import dagger.assisted.AssistedInject
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import li.mercury.adblocker.core.common.result.launchCatching
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.FilterCatalog
import li.mercury.adblocker.core.data.readSection
import li.mercury.adblocker.core.data.repository.AppsRepository
import li.mercury.adblocker.core.data.repository.ListsRepository
import li.mercury.adblocker.core.data.repository.RulesRepository
import li.mercury.adblocker.core.data.repository.allowRule
import li.mercury.adblocker.core.data.repository.blockRule
import li.mercury.adblocker.core.data.repository.hostOf
import li.mercury.adblocker.core.model.BundledExclusions
import li.mercury.adblocker.core.model.DnsOutcome
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.model.PassReason
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.RequestEvent
import li.mercury.adblocker.core.model.RuleCheckResult
import li.mercury.adblocker.core.model.RuleSource
import li.mercury.adblocker.core.model.Verdict
import li.mercury.adblocker.core.model.clampBundledExclusionQuery
import li.mercury.adblocker.core.ui.UiMessage
import li.mercury.adblocker.core.ui.appLabelArgument
import li.mercury.adblocker.core.ui.isolateLtr
import li.mercury.adblocker.feature.activity.api.ActivityFilter

// A rule on the original name cannot lift a block on a CNAME alias.
// Also avoid offering to fix an upstream lookup failure with a local rule.
internal val RequestEvent.canOfferTemporary: Boolean
    get() = when (dns?.outcome) {
        null, DnsOutcome.Blocked -> true
        DnsOutcome.Reply -> dns?.rcode == 0
        DnsOutcome.AliasBlocked, DnsOutcome.Failed, DnsOutcome.Truncated -> false
    }

internal val RequestEvent.canTargetHost: Boolean
    get() = canOfferTemporary && (verdict != Verdict.Passed || reason.leavesDomainRules)

/** Whether domain rules apply to a connection passed on without decryption for this reason. */
private val PassReason?.leavesDomainRules: Boolean
    get() = when (this) {
        PassReason.Pinned,
        PassReason.DomainOnly,
        PassReason.ExclusionsPending,
        PassReason.Excluded,
        PassReason.Sensitive,
        PassReason.Untrusted,
        PassReason.Unverified,
        -> true

        // Trust and temporary exceptions take precedence over rules. A domain rule needs a host name.
        PassReason.Trusted, PassReason.Temporary, PassReason.NoName, PassReason.Other, null -> false
    }

data class RequestUiState(
    /** The request, as the feed received it; null when it is no longer kept. */
    val request: RequestEvent? = null,
    /** The request is no longer kept, as after the process ended: the page closes. */
    val gone: Boolean = false,
    val trustSite: String? = request?.takeIf { it.dns == null }?.let { siteOf(it.host) },
    /** The package a rule for this app alone names. */
    val rulePackage: String? = request?.identity?.rulePackage,
    val app: InstalledApp? = null,
    /** A separate, user-initiated check of the original URL or blocked domain. */
    val rule: RuleCheckResult? = null,
    val ruleCheckPending: Boolean = false,
    val ruleCheckUnavailable: Boolean = false,
    val done: Boolean = false,
    val userAllowRule: String? = null,
    val listTitle: String? = null,
) {
    internal val canCheck: Boolean = request != null && request.canTargetHost && !request.incomplete &&
        when (request.verdict) {
            Verdict.Allowed, Verdict.Blocked -> request.url != null && request.dns == null
            Verdict.HostBlocked -> request.url == null && exceptionHost(request.host) != null
            Verdict.DnsReply, Verdict.DnsFailed, Verdict.Passed -> false
        }

    internal val ruleToRemove: String? = when {
        !canCheck || rule?.hasExceptionField != true -> null
        rule.blocked && rule.source == RuleSource.UserRules -> rule.rule
        !rule.blocked && rule.exceptionSource == RuleSource.UserRules -> rule.exception
        else -> userAllowRule
    }

    internal val canBlock: Boolean = request?.verdict == Verdict.Allowed && ruleToRemove == null && !ruleCheckPending

    internal val canCreateRule = request != null && request.canTargetHost && exceptionHost(request.host) != null

    internal val excludeHttpsHost: String? = request
        ?.takeIf { it.verdict != Verdict.Passed && it.dns == null }
        ?.let { hostOf(it.host) }

    internal val canInspectBundledExclusions: Boolean = request?.verdict == Verdict.Passed && request.reason == PassReason.Excluded

    private val blockedHost: String? = request
        ?.takeIf { it.blocked && it.canTargetHost && !ruleCheckPending }
        ?.let { exceptionHost(it.host) }

    private val removesGlobalBlock = ruleToRemove != null && rule?.blocked == true && rule.source == RuleSource.UserRules &&
        ruleToRemove.substringAfter('$', "").splitToSequence('$', ',').none { it.startsWith("app=") }

    internal val allowHost: String? = blockedHost.takeIf { ruleToRemove == null }
    internal val allowHostInApp: String? = blockedHost.takeIf { rulePackage != null && (ruleToRemove == null || removesGlobalBlock) }

    internal val displayedRule: String? = when {
        rule == null -> null
        rule.blocked -> rule.rule
        else -> rule.exception ?: userAllowRule
    }
    internal val displayedRuleSource: RuleSource? = when {
        rule == null -> null
        rule.blocked -> rule.source
        rule.exception != null -> rule.exceptionSource
        userAllowRule != null -> RuleSource.UserRules
        else -> null
    }
}

data class RequestBundledExclusionsUiState(
    val open: Boolean = false,
    val query: String = "",
    val source: String? = null,
    val result: ReadState<BundledExclusions> = ReadState.Pending,
    val userExclusions: ReadState<List<String>> = ReadState.Pending,
)

@HiltViewModel(assistedFactory = RequestViewModel.Factory::class)
class RequestViewModel @AssistedInject constructor(
    @Assisted requestId: Long,
    recorder: ActivityRecorder,
    private val apps: AppsRepository,
    private val rules: RulesRepository,
    private val lists: ListsRepository,
    activityMessages: ActivityMessages = ActivityMessages(),
    private val filter: ActivityFilter = ActivityFilter(),
) : ViewModel() {
    private val messages = activityMessages.queue
    internal val pendingMessages = messages.pending

    private val request: RequestEvent? = recorder.state.value.feed.events.firstOrNull { it.id == requestId }
    private val hostToCheck = request?.takeIf { it.verdict == Verdict.HostBlocked }?.let { exceptionHost(it.host) }
    private val initial = RequestUiState(request = request, gone = request == null)
    private val revision = MutableStateFlow(0)
    private val done = MutableStateFlow(false)
    private var action: Job? = null
    private val bundledState = MutableStateFlow(RequestBundledExclusionsUiState())
    val bundledExclusions: StateFlow<RequestBundledExclusionsUiState> = bundledState
    private var bundledSearchJob: Job? = null
    val uiState: StateFlow<RequestUiState> = flow {
        emit(initial)
        val request = request ?: return@flow
        val entry = suspendRunCatching { apps.app(request.appKey) }.getOrNull()
        val withApp = initial.copy(app = entry?.app)
        emit(withApp)
        if (initial.canCheck) {
            revision.collect { version ->
                if (version > 0) {
                    emit(withApp.copy(ruleCheckPending = true))
                    val checked = withListTitle(checkRule(request, withApp))
                    if (version == revision.value) emit(checked)
                }
            }
        }
    }.combine(done) { state, complete -> state.copy(done = complete) }
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), initial)

    fun testCurrentRules() {
        if (initial.canCheck && !uiState.value.ruleCheckPending) revision.update { it + 1 }
    }

    private fun refreshTest() {
        revision.update { if (it == 0) it else it + 1 }
    }

    private suspend fun checkRule(request: RequestEvent, state: RequestUiState): RequestUiState {
        val url = request.url
        val rule = suspendRunCatching {
            if (url != null) {
                rules.checkUrl(url, request.page, request.kind, request.appKey, request.method)
            } else {
                rules.checkHost(checkNotNull(hostToCheck), request.appKey)
            }
        }
        val checked = state.copy(rule = rule.getOrNull(), ruleCheckPending = false, ruleCheckUnavailable = rule.isFailure)
        if (request.verdict != Verdict.Allowed || checked.rule?.hasExceptionField != true || checked.rule.exception != null) return checked

        // A host exception is absent from diagnostics when there was no block to override.
        val allowance = suspendRunCatching("read request allow rule") { findUserAllowRule(request.host, checked.rulePackage) }
        return checked.copy(userAllowRule = allowance.getOrNull(), ruleCheckUnavailable = allowance.isFailure)
    }

    private suspend fun withListTitle(state: RequestUiState): RequestUiState {
        val url = (state.displayedRuleSource as? RuleSource.List)?.url ?: return state
        if (FilterCatalog.byUrl(url) != null) return state
        val subscriptions = suspendRunCatching("rule list title") { lists.lists() }.getOrNull()
        return state.copy(listTitle = subscriptions?.firstOrNull { it.url == url }?.title)
    }

    private suspend fun findUserAllowRule(host: String, app: String?): String? {
        val name = exceptionHost(host) ?: return null
        val site = siteOf(name) ?: name
        val hosts = generateSequence(name) { it.takeUnless { it == site }?.substringAfter('.') }
        val candidates = buildList {
            if (app != null) hosts.forEach { add(allowRule(it, app)) }
            hosts.forEach { add(allowRule(it)) }
        }
        val candidateSet = candidates.toHashSet()
        val matches = rules.userRules().lineSequence().map(String::trim).filter(candidateSet::contains).toHashSet()
        return candidates.firstOrNull(matches::contains)
    }

    /** Trusts the site: its connections are no longer decrypted or blocked. */
    fun trustSite() {
        val site = initial.trustSite ?: return
        act {
            rules.trust(site)
            messages.show(UiMessage(R.string.feature_activity_trusted, listOf(isolateLtr(site))))
        }
    }

    fun blockHost() = blockHost(inApp = false)

    fun blockHostInApp() = blockHost(inApp = true)

    private val composer = request?.let {
        RuleComposer(viewModelScope, rules, it) { line ->
            showRuleEdit(R.string.feature_activity_rule_saved, emptyList(), changed = true) { rules.removeRule(line) }
            done.value = true
        }
    }
    internal val draft: StateFlow<GuidedRule?> = composer?.draft ?: MutableStateFlow(null)

    internal fun edit(action: DraftAction) {
        if (this.action?.isActive != true) composer?.dispatch(action)
    }

    fun excludeFromHttps() {
        val host = uiState.value.excludeHttpsHost ?: return
        act {
            val existing = rules.httpsExclusions()
            if (host in existing) {
                messages.show(UiMessage(R.string.feature_activity_https_excluded, listOf(isolateLtr(host))))
                return@act
            }
            val hadForced = "!$host" in existing
            rules.addHttpsExclusion(host)
            messages.show(
                UiMessage(R.string.feature_activity_https_excluded, listOf(isolateLtr(host)), R.string.feature_activity_undo) {
                    suspendRunCatching("undo https exclusion") {
                        if (hadForced) rules.addHttpsExclusion("!$host") else rules.removeHttpsExclusion(host)
                    }.onFailure { showFailure() }
                },
            )
        }
    }

    private fun blockHost(inApp: Boolean) {
        val state = uiState.value
        if (!state.canBlock) return
        val host = state.request?.host ?: return
        val app = if (inApp) state.rulePackage ?: return else null
        val text = if (inApp) R.string.feature_activity_blocked_host_in_app else R.string.feature_activity_blocked_host_everywhere
        addHostRule(blockRule(host, app), text, app)
    }

    fun allowHost() = allowHost(inApp = false)

    fun allowHostInApp() = allowHost(inApp = true)

    private fun allowHost(inApp: Boolean) {
        val state = uiState.value
        val host = (if (inApp) state.allowHostInApp else state.allowHost) ?: return
        val app = if (inApp) state.rulePackage ?: return else null
        val text = if (inApp) R.string.feature_activity_allowed_host_in_app else R.string.feature_activity_allowed_host_everywhere
        addHostRule(allowRule(host, app), text, app)
    }

    private fun addHostRule(rule: String, text: Int, app: String?) = act { request ->
        val args = listOfNotNull(isolateLtr(request.host), app?.let(::ruleAppLabel))
        val changed = rules.addRule(rule)
        showRuleEdit(text, args, changed) { rules.removeRule(rule) }
    }

    fun removeRule() {
        val rule = uiState.value.ruleToRemove ?: return
        act(closeOnSuccess = false) {
            if (!rules.removeRule(rule)) {
                refreshTest()
                messages.show(UiMessage(R.string.feature_activity_rule_not_in_my_rules))
                return@act
            }
            showRuleEdit(R.string.feature_activity_rule_removed, emptyList(), changed = true) { rules.addRule(rule) }
            done.value = true
        }
    }

    private fun showRuleEdit(text: Int, args: List<Any>, changed: Boolean, undo: suspend () -> Unit) {
        refreshTest()
        if (!changed) {
            messages.show(UiMessage(text, args))
            return
        }
        messages.show(
            UiMessage(text, args, actionLabel = R.string.feature_activity_undo) {
                suspendRunCatching("undo request rule", undo).onFailure { showFailure() }
                refreshTest()
            },
        )
    }

    private fun ruleAppLabel(app: String) = appLabelArgument(uiState.value.app?.label ?: app, app)

    fun filterByApp() {
        val appKey = request?.appKey ?: return
        filter.packageName.value = appKey
        done.value = true
    }

    fun openBundledExclusions() {
        val host = request?.host ?: return
        bundledState.update {
            it.copy(
                open = true,
                query = clampBundledExclusionQuery(host),
                source = null,
                result = ReadState.Pending,
                userExclusions = ReadState.Pending,
            )
        }
        queryBundledExclusions(immediate = true)
    }

    fun closeBundledExclusions() {
        bundledSearchJob?.cancel()
        bundledState.update { it.copy(open = false) }
    }

    fun setBundledQuery(query: String) {
        bundledState.update { it.copy(query = clampBundledExclusionQuery(query)) }
        queryBundledExclusions(immediate = false)
    }

    fun setBundledSource(source: String?) {
        bundledState.update { it.copy(source = source) }
        queryBundledExclusions(immediate = true)
    }

    fun retryBundledExclusions() = queryBundledExclusions(immediate = true)

    fun forceDecryptHost(host: String) {
        act(closeOnSuccess = false) {
            val entry = "!$host"
            val existing = rules.httpsExclusions()
            if (entry in existing) return@act
            val hadExclude = host in existing
            rules.addHttpsExclusion(entry)
            val updated = existing.filterNot { it == host } + entry
            bundledState.update { it.copy(userExclusions = ReadState.Available(updated)) }
            messages.show(
                UiMessage(R.string.feature_activity_force_decrypt_added, listOf(isolateLtr(entry)), R.string.feature_activity_undo) {
                    suspendRunCatching("undo force decrypt") {
                        if (hadExclude) rules.addHttpsExclusion(host) else rules.removeHttpsExclusion(entry)
                        bundledState.update { it.copy(userExclusions = ReadState.Available(existing)) }
                    }.onFailure { showFailure() }
                },
            )
        }
    }

    private fun queryBundledExclusions(immediate: Boolean) {
        bundledSearchJob?.cancel()
        bundledSearchJob = viewModelScope.launch {
            if (!immediate) delay(BUNDLED_SEARCH_DEBOUNCE_MS)
            val current = bundledState.value
            val result = readSection {
                rules.bundledHttpsExclusions(
                    source = current.source,
                    query = current.query.trim().ifEmpty { null },
                )
            }
            val userExclusions = readSection { rules.httpsExclusions() }
            bundledState.update { it.copy(result = result, userExclusions = userExclusions) }
        }
    }

    fun forgetPinned() = act { request ->
        apps.forgetPinned(request.appKey, request.host)
        messages.show(UiMessage(R.string.feature_activity_forgotten))
    }

    private fun act(closeOnSuccess: Boolean = true, block: suspend (RequestEvent) -> Unit) {
        val request = request ?: return
        if (action?.isActive == true || draft.value != null) return
        action = viewModelScope.launchCatching("request action", onFailure = { showFailure() }) {
            block(request)
            if (closeOnSuccess) done.value = true
        }
    }

    private fun showFailure() = messages.show(UiMessage(R.string.feature_activity_failed))

    @AssistedFactory
    interface Factory {
        fun create(requestId: Long): RequestViewModel
    }
}

private const val BUNDLED_SEARCH_DEBOUNCE_MS = 180L
