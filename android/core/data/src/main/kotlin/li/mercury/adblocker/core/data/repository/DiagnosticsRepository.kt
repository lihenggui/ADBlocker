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
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.withContext
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.IO
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.AbdClient
import li.mercury.adblocker.core.data.root.ModulePaths.LOCATE
import li.mercury.adblocker.core.data.root.ModulePaths.LOG
import li.mercury.adblocker.core.data.root.ModulePaths.MODULE_DIR
import li.mercury.adblocker.core.data.root.ModulePaths.MODULE_PROP
import li.mercury.adblocker.core.data.root.RootShell
import li.mercury.adblocker.core.data.root.shellQuoted
import li.mercury.adblocker.core.model.BackupImportSummary
import li.mercury.adblocker.core.model.UserscriptSummary
import java.io.File
import java.io.IOException
import javax.inject.Inject

/** The daemon's log, for a bug report. It says what ran and how it ended, never what apps talk to. */
interface DiagnosticsRepository {
    /** Writes the app's log and any available daemon logs into the document the user chose. */
    suspend fun exportLogs(destination: Uri): LogExportResult

    /** Writes a portable JSON backup of settings, lists, rules, and app choices. */
    suspend fun exportBackup(destination: Uri) {}

    /** Restores a portable JSON backup from the document the user chose. */
    suspend fun importBackup(source: Uri): BackupImportSummary = BackupImportSummary(0, 0, 0)

    /** Imports a local `.user.js` userscript from the document the user chose. */
    suspend fun importUserscript(source: Uri): UserscriptSummary = UserscriptSummary(id = "script", name = "script")

    /** Reads [source] and installs it only if [shouldCommit] still holds after reading. */
    suspend fun importUserscriptIf(source: Uri, shouldCommit: suspend () -> Boolean): UserscriptSummary? = if (shouldCommit()) importUserscript(source) else null
}

enum class LogExportResult { Complete, DaemonIncomplete }

internal class RootDiagnosticsRepository @Inject constructor(
    @ApplicationContext private val context: Context,
    private val rootShell: RootShell,
    private val abd: AbdClient,
    private val changes: DataChanges,
    private val documents: DocumentWriter,
    @Dispatcher(IO) private val ioDispatcher: CoroutineDispatcher,
) : DiagnosticsRepository {
    override suspend fun exportLogs(destination: Uri): LogExportResult = withContext(ioDispatcher) {
        exportLogFile(rootShell, context.filesDir.resolve("logs")) { documents.write(destination, it) }
    }

    override suspend fun exportBackup(destination: Uri) {
        val text = abd.exportBackup()
        documents.write(destination, text.toByteArray())
    }

    override suspend fun importBackup(source: Uri): BackupImportSummary {
        val text = withContext(ioDispatcher) {
            val input = context.contentResolver.openInputStream(source) ?: throw IOException("cannot read the file")
            input.use { readLimited(it, MAX_BACKUP_BYTES) }.decodeToString()
        }
        return changes.changing { abd.importBackup(text) }
    }

    override suspend fun importUserscript(source: Uri): UserscriptSummary = importUserscriptIf(source) { true }
        ?: throw IOException("import cancelled")

    override suspend fun importUserscriptIf(source: Uri, shouldCommit: suspend () -> Boolean): UserscriptSummary? {
        val (name, body) = withContext(ioDispatcher) {
            val display = queryDisplayName(context, source) ?: "script.user.js"
            val input = context.contentResolver.openInputStream(source) ?: throw IOException("cannot read the file")
            val text = input.use { readLimited(it, MAX_USERSCRIPT_BYTES) }.decodeToString()
            display to text
        }
        val imported = abd.importUserscriptIf(name, body, shouldCommit)
        if (imported != null) changes.notifyChanged()
        return imported
    }
}

private const val MAX_BACKUP_BYTES = 32 shl 20
private const val MAX_USERSCRIPT_BYTES = 512 shl 10

internal suspend fun exportLogFile(rootShell: RootShell, appLogs: File, write: suspend (ByteArray) -> Unit): LogExportResult {
    val current = LOG.shellQuoted()
    val history = "$LOG.old".shellQuoted()
    // Which root mode is installed, where, comes first: the screens no longer show its version.
    val command = """
        failed=0
        echo "== root mode"
        $LOCATE
        echo "$MODULE_DIR"
        sed -n 's/^version=/version /p; s/^versionCode=/versionCode /p' $MODULE_PROP 2>/dev/null
        echo "== abd.log"
        if [ -e $history ] || [ -L $history ]; then
            tail -n 2000 $history 2>/dev/null || failed=1
        fi
        tail -n 4000 $current 2>/dev/null || failed=1
        exit "${'$'}failed"
    """.trimIndent()
    val daemon = suspendRunCatching { rootShell.run(command, label = "log export") }.getOrNull()
    val app = appLogs.listFiles().orEmpty().sortedBy { it.name }.joinToString("\n") { it.readText() }
    // Both parts are already in memory, so the document is written whole, through
    // the writer that truncates what the user chose to replace.
    val text = buildString {
        appendLine(daemon?.output ?: "== abd.log")
        appendLine("== app")
        appendLine(app)
    }
    write(text.toByteArray())
    return if (daemon?.isSuccess == true) LogExportResult.Complete else LogExportResult.DaemonIncomplete
}
