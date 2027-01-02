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

package li.mercury.adblocker.core.engine

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withContext
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.IO
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean
import javax.inject.Inject
import javax.inject.Singleton

/** Raised when this build does not include the native update dialer library. */
class AppUpdateDialerUnavailableException : Exception("Native update dialer library is unavailable")

/** Runs a streamed command inside a cancellation-safe app-process dialer session. */
interface AppUpdateDialer {
    fun stream(openStream: (bootstrap: String) -> Flow<String>): Flow<String>
}

@Singleton
class NativeAppUpdateDialer @Inject constructor(
    private val api: EngineApi,
    @Dispatcher(IO) private val ioDispatcher: CoroutineDispatcher,
) : AppUpdateDialer {
    override fun stream(openStream: (bootstrap: String) -> Flow<String>): Flow<String> = flow {
        var session: NativeSession? = null
        try {
            withContext(ioDispatcher + NonCancellable) {
                if (!api.available) throw AppUpdateDialerUnavailableException()
                val descriptor = api.openUpdateDialer() ?: throw IOException("App update dialer did not open")
                session = parseSession(descriptor) ?: throw IOException("Malformed app update dialer descriptor")
            }
            currentCoroutineContext().ensureActive()
            emitAll(openStream(checkNotNull(session).bootstrap))
        } finally {
            session?.let { open ->
                withContext(ioDispatcher + NonCancellable) { open.close() }
            }
        }
    }

    private fun parseSession(descriptor: String): NativeSession? {
        val sep = descriptor.indexOf(' ')
        val handle = descriptor.takeIf { sep > 0 }?.substring(0, sep)?.toLongOrNull() ?: return null
        return NativeSession(api, handle, descriptor.substring(sep + 1) + "\n")
    }

    private class NativeSession(
        private val api: EngineApi,
        private val handle: Long,
        val bootstrap: String,
    ) {
        private val closed = AtomicBoolean(false)

        fun close() {
            if (closed.compareAndSet(false, true)) api.closeUpdateDialer(handle)
        }
    }
}
