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

import li.mercury.adblocker.core.data.repository.allowRule
import li.mercury.adblocker.core.data.repository.blockRule
import li.mercury.adblocker.core.model.RequestEvent
import li.mercury.adblocker.core.model.Verdict

internal const val MAX_SELECTED_PAIRS = 3
private const val MAX_CHOICES = 12
private val packagePattern = Regex("[a-zA-Z][a-zA-Z0-9_]*(?:\\.[a-zA-Z][a-zA-Z0-9_]*)*")
private val parameterName = Regex("[A-Za-z][A-Za-z0-9._-]{0,23}")
private val parameterValue = Regex("[A-Za-z0-9._-]{1,24}")
private val privateName = Regex(
    "auth|access|bearer|token|session|cookie|pass|secret|key|email|mail|phone|address|account|user|login|nonce|credential|signature|device|client|uuid|guid|imei|imsi|advertising|tracking|fingerprint|hash|code|^sig$|id$",
    RegexOption.IGNORE_CASE,
)
private val identifier = Regex("[0-9]{5}|[a-fA-F0-9]{12}|[a-zA-Z0-9_-]{25}")
private val sensitiveSegment = Regex("auth|login|reset|verify|token|session|users?|accounts?|invite|password|secret|key|oauth2?", RegexOption.IGNORE_CASE)

internal data class PathTarget(
    val address: String,
    val path: String,
    val pairs: List<String>,
    val omitted: Boolean,
)

internal enum class RuleAudience { Package, All }

internal enum class RuleTest { Ready, Testing, Matched, Miss, Failed, Saving, SaveFailed, Exists }

internal data class GuidedRule(
    val host: String,
    val app: String?,
    val target: PathTarget?,
    val audience: RuleAudience?,
    val allow: Boolean,
    val usePath: Boolean,
    val pairs: Set<String> = emptySet(),
    val test: RuleTest = RuleTest.Ready,
) {
    val saving get() = test == RuleTest.Saving
    val canSave get() = test == RuleTest.Matched || test == RuleTest.SaveFailed

    fun line(): String? {
        val pkg = when (audience) {
            RuleAudience.Package -> app ?: return null
            RuleAudience.All -> null
            null -> return null
        }
        if (!usePath) return if (allow) allowRule(host, pkg) else blockRule(host, pkg)
        val source = target ?: return null
        if (pairs.size > MAX_SELECTED_PAIRS || !source.pairs.containsAll(pairs)) return null
        val prefix = if (allow) "@@" else ""
        val condition = if (pairs.isEmpty()) "(?:\\?|$)" else queryPattern(pairs.sorted())
        val scope = if (pkg == null) "" else ",app=${pkg.lowercase()}"
        // An explicit destination also lets a path exception reach the HTTP matcher
        // when an installed list blocks the entire host before HTTP is read.
        return "$prefix/^${literal(source.address)}$condition/\$match-case,to=$host$scope".takeIf { it.length <= 4096 }
    }

    companion object {
        fun from(request: RequestEvent): GuidedRule? {
            if (!request.canTargetHost) return null
            val host = exceptionHost(request.host) ?: return null
            val target = if (request.incomplete || request.dns != null || request.verdict == Verdict.Passed) null else request.url?.let { pathTarget(host, it) }
            val app = request.identity.rulePackage?.takeIf(packagePattern::matches)
            val audience = if (app == null) null else RuleAudience.Package
            return GuidedRule(host, app, target, audience, allow = request.blocked, usePath = target != null && target.path != "/")
        }
    }
}

private fun pathTarget(host: String, url: String): PathTarget? {
    if (url.length > 2048 || url.any { it.code !in 33..126 }) return null
    val scheme = url.substringBefore("://")
    if (scheme != "http" && scheme != "https") return null
    val tail = url.substringAfter("://", "").substringBefore('#')
    val authority = tail.substringBefore('/').substringBefore('?')
    if (!authority.startsWith(host)) return null
    val port = authority.removePrefix(host)
    if (port.isNotEmpty() && (!port.startsWith(':') || port.drop(1).any { it !in '0'..'9' } || port.drop(1).toIntOrNull() !in 1..65535)) return null
    val path = tail.drop(authority.length).substringBefore('?').ifEmpty { "/" }
    if (path.length > 512 || !path.startsWith('/') || path.any { it in "%@;\\:" }) return null
    if (path.split('/').any { sensitiveSegment.matches(it) || privateName.containsMatchIn(it.substringBefore('=')) || looksPrivate(it) || it == "." || it == ".." }) return null
    val query = tail.substringAfter('?', "")
    val parts = if (query.isEmpty()) emptyList() else query.split('&')
    val pairs = parts.asSequence().filter(::selectable).distinct().take(MAX_CHOICES).toList()
    if (path == "/" && pairs.isEmpty()) return null
    return PathTarget("$scheme://$authority$path", path, pairs, omitted = parts.size > pairs.size)
}

private fun looksPrivate(value: String): Boolean = identifier.containsMatchIn(value) || (value.length >= 12 && value.any(Char::isDigit) && value.any(Char::isLetter))

private fun selectable(pair: String): Boolean {
    val key = pair.substringBefore('=')
    val value = pair.substringAfter('=', "")
    return parameterName.matches(key) && parameterValue.matches(value) &&
        !privateName.containsMatchIn(key) && !looksPrivate(key) && !looksPrivate(value)
}

// Encode rule delimiters separately from regex metacharacters, including literal dollars.
private fun literal(value: String): String = buildString {
    for (c in value) {
        when {
            c.isLetterOrDigit() || c in ":_-~=" -> append(c)
            c in "./" -> append('\\').append(c)
            else -> append("\\x").append(c.code.toString(16).padStart(2, '0'))
        }
    }
}

private fun queryPattern(parts: List<String>): String {
    // The engine has no lookahead. At most three pairs give six orders and
    // a fixed upper bound on both the generated pattern and its compilation.
    fun orders(rest: List<String>): String = rest.joinToString("|") { pair ->
        val suffix = if (rest.size == 1) "" else "&(?:[^&]*&)*(?:${orders(rest - pair)})"
        literal(pair) + suffix
    }
    return "\\?(?:[^&]*&)*(?:${orders(parts)})(?:&|$)"
}
