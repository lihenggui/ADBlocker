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

package li.mercury.adblocker.core.data.hook

import io.github.libxposed.service.XposedService
import io.github.libxposed.service.XposedServiceHelper
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import timber.log.Timber
import javax.inject.Inject
import javax.inject.Singleton

/** A connected LSPosed or Vector. Every member is a binder call, which fails once the framework is gone. */
internal interface HookFramework {
    val name: String

    fun scope(): Set<String>

    /**
     * Has the framework ask the user. [onAnswer] gets the apps they allowed,
     * on a binder thread. It may never run, and runs more than once in a
     * framework that asks for each app separately.
     */
    fun requestScope(packages: Set<String>, onAnswer: (approved: Set<String>) -> Unit)

    fun removeScope(packageName: String)

    /** The IDs of the processes with the module loaded; null if this framework cannot tell. */
    fun hookedProcesses(): Set<Int>?
}

internal interface HookFrameworkSource {
    /** Null while no framework is connected. */
    val framework: StateFlow<HookFramework?>
}

@Singleton
internal class XposedFrameworkSource @Inject constructor() : HookFrameworkSource {
    private val connected = MutableStateFlow<XposedFramework?>(null)
    override val framework: StateFlow<HookFramework?> = connected.asStateFlow()

    init {
        // libxposed keeps one listener per process, and repeats a connection made before this.
        XposedServiceHelper.registerListener(object : XposedServiceHelper.OnServiceListener {
            override fun onServiceBind(service: XposedService) {
                connected.value = XposedFramework(service)
            }

            override fun onServiceDied(service: XposedService) {
                connected.compareAndSet(XposedFramework(service), null)
            }
        })
    }
}

private data class XposedFramework(private val service: XposedService) : HookFramework {
    override val name: String get() = service.frameworkName

    override fun scope(): Set<String> = service.scope.toSet()

    override fun requestScope(packages: Set<String>, onAnswer: (Set<String>) -> Unit) {
        service.requestScope(
            packages.toList(),
            object : XposedService.OnScopeEventListener {
                override fun onScopeRequestApproved(approved: List<String>) = onAnswer(approved.toSet())

                override fun onScopeRequestFailed(message: String) {
                    Timber.i("The framework did not extend the module's scope")
                    onAnswer(emptySet())
                }
            },
        )
    }

    override fun removeScope(packageName: String) = service.removeScope(listOf(packageName))

    override fun hookedProcesses(): Set<Int>? = if (service.apiVersion < XposedService.API_102) null else service.runningTargets.mapTo(HashSet()) { it.pid }
}
