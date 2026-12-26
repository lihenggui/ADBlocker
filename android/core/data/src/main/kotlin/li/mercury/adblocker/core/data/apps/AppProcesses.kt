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

package li.mercury.adblocker.core.data.apps

import android.content.Context
import android.content.pm.PackageManager
import dagger.hilt.android.qualifiers.ApplicationContext
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.root.CommandResult
import li.mercury.adblocker.core.data.root.RootShell
import li.mercury.adblocker.core.data.root.shellQuoted
import java.time.Clock
import java.time.Duration
import java.time.Instant
import java.time.temporal.ChronoUnit
import javax.inject.Inject
import javax.inject.Provider

internal data class AppProcess(val pid: Int, val startedAt: Instant)

/** The processes of personal apps, read and stopped as root. */
internal class AppProcesses @Inject constructor(
    @ApplicationContext private val context: Context,
    private val shell: RootShell,
    private val clock: Provider<Clock>,
) {
    /** The processes of each of [packages], none for an app that is not running. An app that Android does not show us is left out. */
    suspend fun running(packages: Set<String>): Map<String, List<AppProcess>> {
        val output = shell.run("ps -A -o UID,PID,ETIME", label = "processes").orThrow("ps").output
        // In whole seconds, as `ps` counts and the daemon records refusals.
        val byUid = parseProcesses(output, clock.get().instant().truncatedTo(ChronoUnit.SECONDS))
        return packages.mapNotNull { name -> uid(name)?.let { name to byUid[it].orEmpty() } }.toMap()
    }

    suspend fun forceStop(packageName: String) {
        shell.run("am force-stop --user 0 ${packageName.shellQuoted()}", label = "force stop").orThrow("am force-stop")
    }

    private fun uid(packageName: String): Int? = try {
        context.packageManager.getPackageUid(packageName, 0)
    } catch (_: PackageManager.NameNotFoundException) {
        null
    }

    private fun CommandResult.orThrow(command: String): CommandResult = if (isSuccess) this else throw AbdException.CommandFailed("$command: exit $code")
}

/** Reads the `UID PID ETIME` columns of toybox `ps`, by UID. The heading and anything unknown are left out. */
internal fun parseProcesses(output: String, now: Instant): Map<Int, List<AppProcess>> = output.lineSequence().mapNotNull { line ->
    val columns = line.trim().split(WHITESPACE)
    if (columns.size != 3) return@mapNotNull null
    val uid = columns[0].toIntOrNull() ?: return@mapNotNull null
    val pid = columns[1].toIntOrNull() ?: return@mapNotNull null
    val age = parseElapsed(columns[2]) ?: return@mapNotNull null
    uid to AppProcess(pid, now - age)
}.groupBy({ it.first }, { it.second })

/** `[[days-]hours:]minutes:seconds` */
private fun parseElapsed(text: String): Duration? {
    val match = ELAPSED.matchEntire(text) ?: return null
    val (days, hours, minutes, seconds) = match.destructured.toList().map { it.ifEmpty { "0" }.toLong() }
    return Duration.ofDays(days).plusHours(hours).plusMinutes(minutes).plusSeconds(seconds)
}

private val WHITESPACE = Regex("""\s+""")
private val ELAPSED = Regex("""(?:(?:(\d{1,6})-)?(\d{1,2}):)?(\d{1,2}):(\d{1,2})""")
