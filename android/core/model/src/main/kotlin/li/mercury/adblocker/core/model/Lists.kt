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

package li.mercury.adblocker.core.model

import java.time.Instant

/** A filter list subscription, as `abd lists --json` gives it. */
data class FilterList(
    val url: String,
    val enabled: Boolean,
    /** From the list's `! Title:` line; null until it has been downloaded. */
    val title: String?,
    val rules: Int?,
    val updated: Instant?,
    /** Why the last update of this list failed; null after a success. */
    val error: String?,
    /** The active copy was downloaded from the catalog's previous address. */
    val usingPreviousAddress: Boolean = false,
    /** Whether the running engine loaded this exact copy. Null if unconfirmed. */
    val loaded: Boolean? = null,
    val failure: ListFailure? = null,
) {
    /** Whether this subscription was imported from a local file rather than fetched over HTTPS. */
    val isLocal: Boolean get() = url.startsWith("local://")

    /** On but never downloaded: it contributes no rules until a download succeeds. One that is off is not downloaded. */
    val awaitsFirstDownload: Boolean get() = enabled && updated == null && rules == null && !usingPreviousAddress
}

enum class ListFailure { Dns, Connect, Tls, Timeout, Server, Missing, Content, Size }

/** What `abd update --json` reports as it goes. */
sealed interface UpdateEvent {
    data class Started(val lists: Int) : UpdateEvent

    data class ListProgress(
        val url: String,
        val state: ListUpdateState,
        val rules: Int?,
        val error: String?,
    ) : UpdateEvent

    data class Finished(
        val updated: Int,
        val unchanged: Int,
        val failed: Int,
        val exclusionsReady: Boolean = true,
        val exclusionsFailed: Int = 0,
    ) : UpdateEvent {
        val hasFailures: Boolean get() = failed > 0 || exclusionsFailed > 0 || !exclusionsReady
    }
}

enum class ListUpdateState { Fetching, Updated, Unchanged, Failed }

/** Live state of the single list update running in this process. */
data class ListUpdateStatus(
    val generation: Long = 0,
    val running: Boolean = false,
    /** Non-null when this update targets one specific list rather than all enabled lists. */
    val targetUrl: String? = null,
    val total: Int = 0,
    val lists: Map<String, ListUpdateState> = emptyMap(),
    val outcome: ListUpdateOutcome? = null,
) {
    val completed: Int get() = lists.values.count { it != ListUpdateState.Fetching }

    val progress: Float
        get() {
            val count = total.takeIf { it > 0 } ?: lists.size
            return if (count == 0) 0f else (completed.toFloat() / count).coerceIn(0f, 1f)
        }
}

sealed interface ListUpdateOutcome {
    data class Finished(val event: UpdateEvent.Finished) : ListUpdateOutcome

    data object Failed : ListUpdateOutcome
}

/** The user's own rules, checked: those that will not be applied. */
data class RulesCheck(val rules: Int, val issues: List<RuleIssue>)

sealed interface RuleIssueCode {
    enum class Known : RuleIssueCode {
        Option,
        MalformedDirective,
        IncludeNotFollowed,
        ScriptletNoCounterpart,
        ScriptletTrust,
        ScriptletArguments,
    }

    data class Other(val value: String) : RuleIssueCode
}

data class RuleIssueReason(val code: RuleIssueCode, val name: String? = null)

data class RuleIssue(val line: Int, val text: String, val kind: RuleIssueKind, val reason: RuleIssueReason? = null)

enum class RuleIssueKind { Invalid, Unsupported, Inapplicable, Untrusted }

/** What the lists say about one request (`abd check`). */
data class RuleCheckResult(
    val blocked: Boolean,
    val rule: String?,
    val source: RuleSource?,
    val exception: String? = null,
    val exceptionSource: RuleSource? = null,
    /** Daemons that support removing a rule include the `exception` key even when its value is null. */
    val hasExceptionField: Boolean = false,
    val generation: String? = null,
)

sealed interface RuleSource {
    data class List(val url: String) : RuleSource

    data object UserRules : RuleSource
}

/** Read-only view of bundled HTTPS exclusion lists (`abd https-exclusion bundled --json`). */
data class BundledExclusions(
    val ready: Boolean,
    val total: Int,
    val sources: List<BundledExclusionSource>,
    val matched: Int,
    val entries: List<BundledExclusionEntry>,
)

data class BundledExclusionSource(
    val id: String,
    val count: Int,
    val ready: Boolean = count > 0,
)

data class BundledExclusionEntry(
    val rule: String,
    val source: String,
    /** Normalized host accepted by `!host` overrides, or null for narrower wildcard, exact, app-scoped, or IP rules. */
    val overrideHost: String? = null,
)

/** Maximum UTF-8 byte length accepted by `abd https-exclusion bundled --query`. */
const val MAX_BUNDLED_EXCLUSION_QUERY_BYTES: Int = 253

/** Drops ASCII control characters and caps a query to the engine's UTF-8 byte limit. */
fun clampBundledExclusionQuery(raw: String): String {
    val filtered = buildString(raw.length) {
        for (ch in raw) {
            if (ch >= ' ' && ch != '\u007F') append(ch)
        }
    }
    val bytes = filtered.encodeToByteArray()
    if (bytes.size <= MAX_BUNDLED_EXCLUSION_QUERY_BYTES) return filtered
    var end = MAX_BUNDLED_EXCLUSION_QUERY_BYTES
    while (end > 0 && (bytes[end].toInt() and 0xC0) == 0x80) end--
    return bytes.decodeToString(0, end)
}

/**
 * Effective user HTTPS exclusion policy matching the engine's
 * most-specific-suffix precedence (an exclusion wins on an exact tie).
 */
class HttpsExclusionPolicy(entries: Collection<String>) {
    private val excluded: Set<String>
    private val included: Set<String>

    init {
        val exc = HashSet<String>()
        val inc = HashSet<String>()
        for (raw in entries) {
            val trimmed = raw.trim()
            if (trimmed.startsWith('!')) {
                val host = trimmed.substring(1).trim().trimEnd('.').lowercase()
                if (host.isNotEmpty()) {
                    exc.remove(host)
                    inc.add(host)
                }
            } else {
                val host = trimmed.trimEnd('.').lowercase()
                if (host.isNotEmpty()) {
                    inc.remove(host)
                    exc.add(host)
                }
            }
        }
        excluded = exc
        included = inc
    }

    /** Whether [host] is overridden by an exact or inherited `!domain` entry without a more-specific exclusion. */
    fun isOverridden(host: String): Boolean {
        var suffix = host.trim().trimEnd('.').lowercase()
        if (suffix.isEmpty()) return false
        while (true) {
            if (suffix in excluded) return false
            if (suffix in included) return true
            val dot = suffix.indexOf('.')
            if (dot < 0 || dot + 1 >= suffix.length) return false
            suffix = suffix.substring(dot + 1)
        }
    }
}
