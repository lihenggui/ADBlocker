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

/** The apps that the LSPosed module in this APK is enabled for. */
data class HookScope(
    /** What the connected framework calls itself, such as Vector. */
    val framework: String,
    val packages: Set<String>,
)

/** The switch that lets an app accept our certificate. */
data class CertificateOption(
    val accepts: Boolean,
    /** The app refused a host again with the module loaded, so the module does not help. */
    val stillRejects: Boolean = false,
)

/** The user is asked in [framework] to enable the module for an app, or has not allowed it. */
data class CertificateRequest(val packageName: String, val framework: String, val refused: Boolean = false)

/** When an app starts or stops accepting our certificate: the module is loaded as a process starts. */
enum class HookEffect { AfterRestart, NextStart }
