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

package li.mercury.adblocker

import com.android.build.api.dsl.CommonExtension
import org.gradle.api.JavaVersion
import org.gradle.api.Project
import org.gradle.api.tasks.testing.Test
import org.gradle.kotlin.dsl.withType

/** SDK levels and language level shared by every Android module. */
internal fun Project.configureKotlinAndroid(commonExtension: CommonExtension) {
    commonExtension.apply {
        compileSdk = 37
        // Compose 1.13 is built against the minor release 37.1 or later.
        compileSdkMinor = 2
        defaultConfig.apply {
            // Filtering through a VPN needs Android 10 (getConnectionOwnerUid); the
            // root module needs a GKI 2.0 kernel, Android 12, which the device check
            // asks for when the root module is chosen.
            minSdk = 29
        }
        compileOptions.apply {
            sourceCompatibility = JavaVersion.VERSION_17
            targetCompatibility = JavaVersion.VERSION_17
        }
        // Unit tests run on the JVM: Android calls such as SystemClock and
        // Log return defaults there instead of failing.
        testOptions.unitTests.isReturnDefaultValues = true
    }
    configureScreenshotTests()
}

private fun Project.configureScreenshotTests() {
    val isRoborazziTask = gradle.startParameter.taskNames.any {
        it.contains("Roborazzi", ignoreCase = true)
    }
    val includeScreenshotTests = providers.gradleProperty("includeScreenshotTests").orNull == "true"
    tasks.withType<Test>().configureEach {
        if (isRoborazziTask) {
            include("**/*ScreenshotTests.class", "**/*ScreenshotTests$*.class")
            filter { isFailOnNoMatchingTests = false }
        } else if (!includeScreenshotTests) {
            exclude("**/*ScreenshotTests.class", "**/*ScreenshotTests$*.class")
        }
    }
}
