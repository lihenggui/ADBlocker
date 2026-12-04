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

package li.mercury.adblocker.feature.settings.impl

import androidx.annotation.StringRes
import li.mercury.adblocker.core.model.DnsBlockMode
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import java.net.InetAddress

private const val MAX_SERVER_LEN = 256
private const val MAX_BOOTSTRAP_IPS = 4

internal data class DnsPreset(
    val id: String,
    val name: String,
    @StringRes val tag: Int,
    val mode: DnsMode,
    val server: String,
    val host: String,
    val bootstrap: String,
)

internal val DNS_PRESETS = listOf(
    DnsPreset("cf-doh", "Cloudflare", R.string.feature_settings_dns_tag_fast, DnsMode.Doh, "https://cloudflare-dns.com/dns-query", "cloudflare-dns.com", "1.1.1.1, 1.0.0.1"),
    DnsPreset("ag-doh", "AdGuard", R.string.feature_settings_dns_tag_blocks_ads, DnsMode.Doh, "https://dns.adguard-dns.com/dns-query", "dns.adguard-dns.com", "94.140.14.14, 94.140.15.15"),
    DnsPreset("q9-doh", "Quad9", R.string.feature_settings_dns_tag_security, DnsMode.Doh, "https://dns.quad9.net/dns-query", "dns.quad9.net", "9.9.9.9, 149.112.112.112"),
    DnsPreset("gg-doh", "Google", R.string.feature_settings_dns_tag_reliable, DnsMode.Doh, "https://dns.google/dns-query", "dns.google", "8.8.8.8, 8.8.4.4"),
    DnsPreset("gg-dot", "Google", R.string.feature_settings_dns_tag_reliable, DnsMode.Dot, "dns.google", "dns.google", "8.8.8.8, 8.8.4.4"),
    DnsPreset("cf-dot", "Cloudflare", R.string.feature_settings_dns_tag_fast, DnsMode.Dot, "one.one.one.one", "one.one.one.one", "1.1.1.1, 1.0.0.1"),
    DnsPreset("ag-dot", "AdGuard", R.string.feature_settings_dns_tag_blocks_ads, DnsMode.Dot, "dns.adguard-dns.com", "dns.adguard-dns.com", "94.140.14.14, 94.140.15.15"),
    DnsPreset("q9-dot", "Quad9", R.string.feature_settings_dns_tag_security, DnsMode.Dot, "dns.quad9.net", "dns.quad9.net", "9.9.9.9, 149.112.112.112"),
)

internal fun presetsFor(mode: DnsMode): List<DnsPreset> = DNS_PRESETS.filter { it.mode == mode }

internal fun matchPreset(mode: DnsMode, server: String?, bootstrap: List<String>): DnsPreset? = server?.trim()?.let { trimmed ->
    DNS_PRESETS.firstOrNull { preset ->
        preset.mode == mode &&
            preset.server.equals(trimmed, ignoreCase = true) &&
            parseBootstrapTokens(preset.bootstrap) == bootstrap
    }
}

/** Validation state matching `abd-engine/src/dns_config.rs` rules. */
enum class DnsServerIssue { InvalidDoh, InvalidDot }

enum class DnsBootstrapIssue { RequiredForHostname, TooMany, InvalidIp }

/** Immutable draft kept in [AdvancedSettingsViewModel] so edits survive rotation and transient read failures. */
data class DnsDraft(
    val mode: DnsMode,
    val lastEncryptedMode: DnsMode,
    val server: String,
    val bootstrap: String,
    val isCustom: Boolean,
    val bootstrapFromPreset: Boolean,
    val presetHost: String?,
    val blockMode: DnsBlockMode,
    val cname: Boolean,
    val blockDot853: Boolean,
) {
    val encryptedMode: DnsMode get() = if (mode != DnsMode.System) mode else lastEncryptedMode

    internal val selectedPreset: DnsPreset?
        get() = if (isCustom) null else matchPreset(encryptedMode, server, parseBootstrapTokens(bootstrap))

    val serverIssue: DnsServerIssue? get() = validateServer(mode, server)

    val bootstrapIssue: DnsBootstrapIssue? get() = validateBootstrap(mode, server, bootstrap)

    val isValid: Boolean get() = mode == DnsMode.System || (server.isNotBlank() && serverIssue == null && bootstrapIssue == null)

    fun isDirtyComparedTo(baseline: DnsConfig): Boolean = buildConfig() != baseline

    fun withMode(next: DnsMode): DnsDraft {
        if (next == DnsMode.System) return copy(mode = next)
        val tokens = parseBootstrapTokens(bootstrap)
        // Returning from System DNS to the same encrypted mode preserves any existing draft untouched.
        if (mode == DnsMode.System && next == lastEncryptedMode && (isCustom || server.isNotBlank() || bootstrap.isNotBlank())) {
            return copy(mode = next)
        }
        val matched = matchPreset(next, server, tokens)
        if (matched != null) return applyPreset(matched)
        return if (!isCustom || (server.isBlank() && bootstrap.isBlank())) {
            applyPreset(presetsFor(next).first())
        } else {
            copy(mode = next, lastEncryptedMode = next)
        }
    }

    internal fun applyPreset(preset: DnsPreset): DnsDraft = copy(
        mode = preset.mode,
        lastEncryptedMode = preset.mode,
        server = preset.server,
        bootstrap = preset.bootstrap,
        isCustom = false,
        bootstrapFromPreset = true,
        presetHost = preset.host,
    )

    fun selectCustom(): DnsDraft = copy(isCustom = true)

    fun withServer(next: String): DnsDraft {
        val nextHost = extractDnsHost(encryptedMode, next)
        val clearPresetBootstrap = bootstrapFromPreset && presetHost != null && !nextHost.equals(presetHost, ignoreCase = true)
        return copy(
            server = next,
            bootstrap = if (clearPresetBootstrap) "" else bootstrap,
            bootstrapFromPreset = if (clearPresetBootstrap) false else bootstrapFromPreset,
            presetHost = if (clearPresetBootstrap) null else presetHost,
        )
    }

    fun withBootstrap(next: String): DnsDraft = copy(
        bootstrap = next,
        bootstrapFromPreset = false,
        presetHost = null,
    )

    fun buildConfig(): DnsConfig {
        val ips = parseBootstrapTokens(bootstrap)
        return DnsConfig(
            mode = mode,
            server = server.trim().ifEmpty { null }.takeIf { mode != DnsMode.System },
            bootstrap = if (mode == DnsMode.System) emptyList() else ips,
            blockResponse = blockMode,
            cnameUncloaking = cname,
            blockDot853 = blockDot853,
        )
    }

    companion object {
        fun from(config: DnsConfig): DnsDraft {
            val preset = matchPreset(config.mode, config.server, config.bootstrap)
            val encrypted = if (config.mode == DnsMode.Dot) DnsMode.Dot else DnsMode.Doh
            return DnsDraft(
                mode = config.mode,
                lastEncryptedMode = encrypted,
                server = config.server.orEmpty(),
                bootstrap = config.bootstrap.joinToString(", "),
                isCustom = config.mode != DnsMode.System && preset == null,
                bootstrapFromPreset = preset != null,
                presetHost = preset?.host,
                blockMode = config.blockResponse,
                cname = config.cnameUncloaking,
                blockDot853 = config.blockDot853,
            )
        }
    }
}

private fun parseBootstrapTokens(raw: String): List<String> = raw.split(',').map(String::trim).filter(String::isNotEmpty)

private fun validateServer(mode: DnsMode, raw: String): DnsServerIssue? {
    val trimmed = raw.trim()
    if (mode == DnsMode.System || trimmed.isEmpty()) return null
    val host = extractDnsHost(mode, trimmed)
    val invalid = trimmed.length > MAX_SERVER_LEN ||
        trimmed.any { it.code !in 0x21..0x7E } ||
        host == null ||
        !isValidTlsHost(host)
    if (!invalid) return null
    return if (mode == DnsMode.Doh) DnsServerIssue.InvalidDoh else DnsServerIssue.InvalidDot
}

private fun validateBootstrap(mode: DnsMode, server: String, bootstrap: String): DnsBootstrapIssue? {
    if (mode == DnsMode.System) return null
    val tokens = parseBootstrapTokens(bootstrap)
    if (tokens.size > MAX_BOOTSTRAP_IPS) return DnsBootstrapIssue.TooMany
    if (tokens.any { !isValidUpstreamIp(it) }) return DnsBootstrapIssue.InvalidIp
    val host = extractDnsHost(mode, server.trim())
    val needsBootstrap = host != null && !isIpLiteralSyntax(host)
    return if (needsBootstrap && tokens.isEmpty()) DnsBootstrapIssue.RequiredForHostname else null
}

internal fun extractDnsHost(mode: DnsMode, raw: String): String? {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return null
    val authority = when (mode) {
        DnsMode.System -> return null

        DnsMode.Doh -> {
            if (!trimmed.startsWith("https://")) return null
            val rest = trimmed.removePrefix("https://")
            val slash = rest.indexOf('/')
            val path = if (slash >= 0) rest.substring(slash) else "/dns-query"
            if (path.contains('?') || path.contains('#')) return null
            if (slash >= 0) rest.substring(0, slash) else rest
        }

        DnsMode.Dot -> trimmed.removePrefix("tls://")
    }
    return splitAuthorityHost(authority)
}

private fun splitAuthorityHost(authority: String): String? {
    if (authority.isEmpty() || authority.contains('/')) return null
    if (authority.startsWith('[')) {
        val close = authority.indexOf(']')
        if (close <= 1) return null
        val ip = authority.substring(1, close)
        val tail = authority.substring(close + 1)
        if (tail.isNotEmpty() && !isValidPortSuffix(tail)) return null
        return ip
    }
    val colon = authority.lastIndexOf(':')
    if (colon > 0 && !authority.substring(0, colon).contains(':')) {
        if (!isValidPortSuffix(authority.substring(colon))) return null
        return authority.substring(0, colon)
    }
    return authority
}

private fun isValidPortSuffix(suffix: String): Boolean {
    if (!suffix.startsWith(':')) return false
    val port = suffix.substring(1).toIntOrNull() ?: return false
    return port in 1..65535
}

private fun isValidTlsHost(host: String): Boolean {
    if (host.isEmpty() || host.contains('/')) return false
    if (isIpLiteralSyntax(host)) return isValidUpstreamIp(host)
    val labels = host.trimEnd('.').split('.')
    return labels.isNotEmpty() && labels.all { label ->
        label.length in 1..63 &&
            label.first().isLetterOrDigit() &&
            label.last().isLetterOrDigit() &&
            label.all { it.isLetterOrDigit() || it == '-' }
    }
}

private fun isIpLiteralSyntax(value: String): Boolean {
    if (value.isEmpty()) return false
    val ipv4Parts = value.split('.')
    if (ipv4Parts.size == 4 && ipv4Parts.all { it.isNotEmpty() && it.all(Char::isDigit) && (it.toIntOrNull() ?: -1) in 0..255 }) {
        return true
    }
    return value.contains(':') && value.all { it.isDigit() || it in 'a'..'f' || it in 'A'..'F' || it == ':' || it == '.' }
}

private fun isValidUpstreamIp(value: String): Boolean {
    if (!isIpLiteralSyntax(value)) return false
    return try {
        val addr = InetAddress.getByName(value)
        !addr.isLoopbackAddress && !addr.isAnyLocalAddress && !addr.isMulticastAddress
    } catch (_: Exception) {
        false
    }
}
