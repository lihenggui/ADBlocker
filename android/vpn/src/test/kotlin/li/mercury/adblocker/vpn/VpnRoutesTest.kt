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

package li.mercury.adblocker.vpn

import java.math.BigInteger
import java.net.InetAddress
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class VpnRoutesTest {
    @Test
    fun givenIpv4Exclusions_whenComputingRoutes_thenTheyPartitionTheAddressSpace() {
        assertExactCoverage(
            included = VpnRoutes.includedIpv4,
            excluded = VpnRoutes.excludedIpv4,
            addressBits = 32,
            expectedExclusions = listOf(
                addressValue("169.254.0.0")..addressValue("169.254.255.255"),
                addressValue("224.0.0.0")..addressValue("239.255.255.255"),
                addressValue("255.255.255.255")..addressValue("255.255.255.255"),
            ),
        )
    }

    @Test
    fun givenIpv6Exclusions_whenComputingRoutes_thenTheyPartitionTheAddressSpace() {
        assertExactCoverage(
            included = VpnRoutes.includedIpv6,
            excluded = VpnRoutes.excludedIpv6,
            addressBits = 128,
            expectedExclusions = listOf(
                addressValue("fe80::")..addressValue("febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
                addressValue("ff00::")..addressValue("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
            ),
        )
    }

    @Test
    fun givenDiscoveryAddresses_whenMatchingRoutes_thenTheyStayOutsideTheTunnel() {
        val ipv4 = listOf("169.254.0.1", "169.254.255.254", "224.0.0.251", "239.255.255.250", "255.255.255.255")
        val ipv6 = listOf("fe80::1", "ff02::fb", "ff00::1")
        ipv4.forEach { assertFalse(VpnRoutes.includedIpv4.matches(it), it) }
        ipv6.forEach { assertFalse(VpnRoutes.includedIpv6.matches(it), it) }
    }

    @Test
    fun givenOtherAddresses_whenMatchingRoutes_thenTheyStayInsideTheTunnel() {
        val ipv4 = listOf(
            "0.0.0.1",
            AdblockerVpnService.IPV4_DNS,
            "169.253.255.255",
            "169.255.0.0",
            "172.16.0.1",
            "192.168.1.1",
            "223.255.255.255",
            "240.0.0.0",
            "255.255.255.254",
        )
        val ipv6 = listOf(
            "::1",
            "2001:db8::1",
            AdblockerVpnService.IPV6_DNS,
            "fe7f:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fec0::1",
            "feff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        )
        ipv4.forEach { assertTrue(VpnRoutes.includedIpv4.matches(it), it) }
        ipv6.forEach { assertTrue(VpnRoutes.includedIpv6.matches(it), it) }
    }

    private fun assertExactCoverage(
        included: List<VpnRoutes.Prefix>,
        excluded: List<VpnRoutes.Prefix>,
        addressBits: Int,
        expectedExclusions: List<ClosedRange<BigInteger>>,
    ) {
        (included + excluded).forEach { assertEquals(addressBits, it.address.address.size * Byte.SIZE_BITS) }
        assertEquals(expectedExclusions, excluded.map { it.range() })

        // A gap or overlap makes the next start differ from the previous end plus one.
        val ranges = (included.map { it.range() } + expectedExclusions).sortedBy { it.start }
        var nextStart = BigInteger.ZERO
        for (range in ranges) {
            assertEquals(nextStart, range.start, "Gap or overlap at ${range.start.toString(16)}")
            nextStart = range.endInclusive + BigInteger.ONE
        }
        assertEquals(BigInteger.ONE.shiftLeft(addressBits), nextStart)
    }

    private fun List<VpnRoutes.Prefix>.matches(address: String): Boolean {
        val value = addressValue(address)
        return any { value in it.range() }
    }

    private fun VpnRoutes.Prefix.range(): ClosedRange<BigInteger> {
        val bytes = address.address
        val first = BigInteger(1, bytes)
        val addressBits = bytes.size * Byte.SIZE_BITS
        assertTrue(length in 0..addressBits)
        val size = BigInteger.ONE.shiftLeft(addressBits - length)
        assertEquals(BigInteger.ZERO, first.mod(size), "Unaligned route ${address.hostAddress}/$length")
        return first..(first + size - BigInteger.ONE)
    }

    private fun addressValue(address: String): BigInteger = BigInteger(1, InetAddress.getByName(address).address)
}
