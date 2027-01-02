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

import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import android.content.pm.PermissionInfo
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.model.APP_LIST_PERMISSION
import li.mercury.adblocker.core.model.AppIconSource
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE)
class AppPlatformInfoTest {
    private val application get() = RuntimeEnvironment.getApplication()
    private val platform get() = AndroidAppPlatformInfo(application, Dispatchers.Unconfined, InstalledAppsSource(application, Dispatchers.Unconfined, CoroutineScope(Dispatchers.Unconfined)))

    private fun define(protection: Int, bySystem: Boolean = true) {
        val definer = "com.example.security"
        shadowOf(application.packageManager).installPackage(
            PackageInfo().apply {
                packageName = definer
                applicationInfo = ApplicationInfo().apply {
                    packageName = definer
                    flags = if (bySystem) ApplicationInfo.FLAG_SYSTEM else 0
                }
            },
        )
        shadowOf(application.packageManager).addPermissionInfo(
            PermissionInfo().apply {
                name = APP_LIST_PERMISSION
                packageName = definer
                protectionLevel = protection
            },
        )
    }

    @Test
    fun givenAnAppThatIsNotInstalled_whenAppsAreRead_thenOnlyTheOthersAreGiven() = runTest {
        shadowOf(application.packageManager).installPackage(
            PackageInfo().apply {
                packageName = "com.example.news"
                lastUpdateTime = 7
                applicationInfo = ApplicationInfo().apply {
                    packageName = "com.example.news"
                    nonLocalizedLabel = "News"
                }
            },
        )

        val apps = platform.personalApps(setOf("com.example.news", "com.example.missing"))

        assertEquals(setOf("com.example.news"), apps.keys)
        assertEquals("News", apps.getValue("com.example.news").label)
        assertEquals(AppIconSource("com.example.news", "7"), apps.getValue("com.example.news").icon)
    }

    @Test
    fun givenASystemWithoutTheAppListPermission_whenChecked_thenTheListIsNotWithheld() = runTest {
        assertFalse(platform.appListWithheld())
    }

    @Test
    fun givenADangerousAppListPermissionOfTheSystemNotGranted_whenChecked_thenTheListIsWithheld() = runTest {
        define(PermissionInfo.PROTECTION_DANGEROUS)

        assertTrue(platform.appListWithheld())
    }

    @Test
    fun givenTheAppListPermissionDefinedByAnAppThatIsNotPartOfTheSystem_whenChecked_thenTheListIsNotWithheld() = runTest {
        define(PermissionInfo.PROTECTION_DANGEROUS, bySystem = false)

        assertFalse(platform.appListWithheld())
    }

    @Test
    fun givenTheAppListPermissionGranted_whenChecked_thenTheListIsNotWithheld() = runTest {
        define(PermissionInfo.PROTECTION_DANGEROUS)
        shadowOf(application).grantPermissions(APP_LIST_PERMISSION)

        assertFalse(platform.appListWithheld())
    }

    @Test
    fun givenAnAppListPermissionThatIsNotRuntime_whenChecked_thenTheListIsNotWithheld() = runTest {
        define(PermissionInfo.PROTECTION_NORMAL)

        assertFalse(platform.appListWithheld())
    }
}
