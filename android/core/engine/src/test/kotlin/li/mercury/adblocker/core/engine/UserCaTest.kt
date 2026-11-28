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

import android.content.Context
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.security.KeyStore
import java.security.cert.CertificateFactory
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE)
class UserCaTest {
    private val context = RuntimeEnvironment.getApplication()
    private val prefs = context.getSharedPreferences("user_ca", Context.MODE_PRIVATE)
    private val file = context.filesDir.resolve("engine/ca/user.pem")
    private val store = KeyStore.getInstance("JKS").apply { load(null) }
    private val userCa = UserCa(context) { store }

    @Test
    fun givenUncachedAuthority_whenCheckingInstallation_thenThePemFingerprintIsCached() {
        writePem()
        store.setCertificateEntry("user:authority", certificate())
        assertNull(prefs.getString("fingerprint", null))

        assertTrue(userCa.installed())
        assertNotNull(prefs.getString("fingerprint", null))
        assertTrue(file.delete())
        assertTrue(userCa.installed())
    }

    @Test
    fun givenUncachedAuthorityOnlyInSystemStore_whenCheckingInstallation_thenItIsReportedAbsent() {
        writePem()
        store.setCertificateEntry("system:authority", certificate())

        assertFalse(userCa.installed())
    }

    @Test
    fun givenMissingFingerprint_whenPemIsMissingOrInvalid_thenTheCacheStaysEmpty() {
        assertFalse(userCa.installed())
        writePem("invalid certificate")
        assertFalse(userCa.installed())
        assertNull(prefs.getString("fingerprint", null))
    }

    private fun writePem(pem: String = TEST_CERTIFICATE) {
        file.parentFile!!.mkdirs()
        file.writeText(pem)
    }

    private fun certificate() = TEST_CERTIFICATE.byteInputStream().use {
        CertificateFactory.getInstance("X.509").generateCertificate(it)
    }

    private companion object {
        val TEST_CERTIFICATE = """
            -----BEGIN CERTIFICATE-----
            MIIBgjCCASmgAwIBAgIUb1bMflha8UCHbUMzP/sZTdF3feQwCgYIKoZIzj0EAwIw
            FjEUMBIGA1UEAwwLVGVzdCBWUE4gQ0EwIBcNMjYxMTI4MTg1MzMyWhgPMjEyNjEx
            MDQxODUzMzJaMBYxFDASBgNVBAMMC1Rlc3QgVlBOIENBMFkwEwYHKoZIzj0CAQYI
            KoZIzj0DAQcDQgAEjSej1XqC0zctRqoXOJwcKFMACoAhjTRlCleeVHcsDjC7ej1a
            vDFd2WVVkv+8X4SNrrGTBvo+4cu4Bba4TvHed6NTMFEwHQYDVR0OBBYEFJ3WYQNH
            8F9g1RJrgp7i47FqAW0hMB8GA1UdIwQYMBaAFJ3WYQNH8F9g1RJrgp7i47FqAW0h
            MA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDRwAwRAIgM3COqOp1uV74b2kx
            gNGhjmXeu9ZnCXUPnnYcUIozdYkCIC7Csy+B8o1LTZYAYFOTcTkUpGBItlGRxd0i
            x6EIfkss
            -----END CERTIFICATE-----
        """.trimIndent()
    }
}
