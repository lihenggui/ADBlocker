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

/**
 * What `abd status --json` says. Fields only a running daemon knows are null
 * when it is not running.
 */
data class DaemonStatus(
    val running: Boolean,
    val pid: Int?,
    val startedAt: Instant?,
    /** The module's version name, as in module.prop. */
    val version: String?,
    val apps: Int?,
    val rules: Int?,
    val hostRules: Int?,
    val exclusions: Int?,
    /** Paused for every app: no packet filter rules at all. */
    val paused: Boolean,
    /** When a global pause ends by itself; null for one that lasts until resumed. */
    val resumeAt: Instant?,
    val ipv6: Boolean?,
    val listsUpdated: Instant?,
    /** Whether connections are decrypted at all; null from a module that does not say. */
    val urlFiltering: Boolean? = null,
    val filteringScope: FilteringScope = FilteringScope.Chosen,
    /** Whether elements the lists name are hidden on decrypted pages; null from a module that does not say. */
    val cosmetic: Boolean? = null,
    /**
     * When the module turned itself off because a boot did not finish; null
     * when it did not, or from a module that does not say. It stays off
     * until it is started again.
     */
    val bootGuard: Instant? = null,
    /** App UIDs armed by the root daemon, when it reports them. */
    val filteringApps: Int? = null,
    /** Whether recent activity events are buffered in memory while nobody watches. */
    val activityBuffer: Boolean = false,
)

enum class FilteringScope {
    Chosen,
    User,
    All,
    ;

    /** Whether personal apps are filtered automatically with exclusions. */
    val isAutomatic: Boolean get() = this != Chosen

    /** Whether automatic personal filtering covers only user-installed apps. */
    val userAppsOnly: Boolean get() = this == User
}

data class AppSelections(
    val scope: FilteringScope = FilteringScope.Chosen,
    val chosen: Set<String> = emptySet(),
    val excluded: Set<String> = emptySet(),
)

/** How much of an app's traffic can be filtered. */
enum class FilterLevel {
    /** Decrypted, and every request judged by the full lists. */
    Full,

    /** Never decrypted; only rules that block a whole host apply. */
    Hosts,
}

/** An app chosen for filtering, as `abd app list --json` says. */
data class FilteredApp(
    val packageName: String,
    /** Effective HTTP filtering, or null when the app is unavailable. */
    val httpLevel: FilterLevel?,
    /** When a pause of this app ends; null when it is not paused. */
    val pausedUntil: Instant?,
    /** Effective HTTPS filtering, or null when the app is unavailable. */
    val level: FilterLevel? = httpLevel,
    /** Why HTTPS filtering is limited to domains. */
    val levelReason: LevelReason? = if (level == FilterLevel.Hosts) LevelReason.UrlFilteringOff else null,
    val profileSerial: Long? = null,
    val unavailableReason: AppUnavailableReason? = null,
    /** Whether HTTPS URL filtering is enabled for this app (on by default). */
    val httpsEnabled: Boolean = true,
    /** Whether page element hiding is enabled for this app (on by default). */
    val cosmeticEnabled: Boolean = true,
) {
    val appKey: String get() = AppIdentity(packageName, profileSerial).key
}

/** Why an app is filtered by domain only. */
enum class LevelReason {
    /** URL filtering is turned off for every app. */
    UrlFilteringOff,

    /** HTTPS filtering is turned off for this app. */
    AppHttpsOff,

    /** Without root: the authority is not in the user store, which the user installs it into. */
    CaNotInstalled,

    /** HTTPS exclusions have not been downloaded yet. */
    ExclusionsPending,

    /** The work profile's trust store does not have the filtering certificate. */
    ProfileTrustUnavailable,

    /** The engine did not give a recognized reason. */
    Unknown,
}

/** A host an app would not accept our certificate for, and since when. */
data class PinnedHost(
    val packageName: String,
    val host: String,
    val since: Instant,
    val profileSerial: Long? = null,
) {
    val appKey: String get() = AppIdentity(packageName, profileSerial).key
}

/** Result of importing a local configuration backup. */
data class BackupImportSummary(
    val lists: Int,
    val rules: Int,
    val apps: Int,
    val skippedApps: List<String> = emptyList(),
)

enum class DnsMode { System, Dot, Doh }

enum class DnsBlockMode { Zero, Nxdomain, Refused }

/** Upstream DNS and DNS blocking configuration (`abd dns --json`). */
data class DnsConfig(
    val mode: DnsMode = DnsMode.System,
    val server: String? = null,
    val bootstrap: List<String> = emptyList(),
    val blockResponse: DnsBlockMode = DnsBlockMode.Zero,
    val cnameUncloaking: Boolean = true,
    val blockDot853: Boolean = false,
)

/** Opt-in Stealth tracking protection configuration (`abd stealth --json`). */
data class StealthConfig(
    val hideReferer: Boolean = false,
    val stripTrackingParams: Boolean = false,
    val stripClientData: Boolean = false,
    val sendGpc: Boolean = false,
    val blockThirdPartyCookies: Boolean = false,
) {
    val activeCount: Int
        get() = listOf(hideReferer, stripTrackingParams, stripClientData, sendGpc, blockThirdPartyCookies).count { it }
}

/** A locally installed `.user.js` userscript (`abd userscripts --json`). */
data class UserscriptSummary(
    val id: String,
    val name: String,
    val version: String? = null,
    val description: String? = null,
    val enabled: Boolean = true,
    val runAt: String = "document-end",
    val matchCount: Int = 0,
    val bytes: Int = 0,
)

enum class ProxyMode { Off, Socks5, Http }

/** VPN-mode outbound proxy configuration (`abd proxy --json`). */
data class ProxyConfig(
    val mode: ProxyMode = ProxyMode.Off,
    val host: String? = null,
    val port: Int = 0,
    val username: String? = null,
    val hasPassword: Boolean = false,
    val bypass: List<String> = emptyList(),
    val udpDirectFallback: Boolean = false,
)

/** How a proxy settings save treats the stored password. */
sealed interface ProxyPasswordUpdate {
    data object Keep : ProxyPasswordUpdate

    data object Clear : ProxyPasswordUpdate

    data class Set(val value: String) : ProxyPasswordUpdate
}
