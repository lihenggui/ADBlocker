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

import java.net.InetAddress

/**
 * Keeps discovery traffic on the underlying network so local peers can reply
 * directly to the app. Private unicast ranges also carry the VPN's virtual DNS.
 */
internal object VpnRoutes {
    data class Prefix(val address: InetAddress, val length: Int) {
        constructor(address: String, length: Int) : this(InetAddress.getByName(address), length)
    }

    val excludedIpv4 = listOf(
        Prefix("169.254.0.0", 16),
        Prefix("224.0.0.0", 4),
        Prefix("255.255.255.255", 32),
    )
    val excludedIpv6 = listOf(
        Prefix("fe80::", 10),
        Prefix("ff00::", 8),
    )

    // API 29–32 can only add routes. Cover exactly the space between exclusions.
    val includedIpv4 by lazy { buildList { addComplement(ByteArray(4), 0, excludedIpv4) } }
    val includedIpv6 by lazy { buildList { addComplement(ByteArray(16), 0, excludedIpv6) } }

    /** Split only prefixes that contain an exclusion, leaving disjoint routes at the leaves. */
    private fun MutableList<Prefix>.addComplement(network: ByteArray, length: Int, exclusions: List<Prefix>) {
        if (exclusions.isEmpty()) {
            add(Prefix(InetAddress.getByAddress(network), length))
            return
        }
        if (exclusions.any { it.length == length }) return

        val byteIndex = length / Byte.SIZE_BITS
        val bitMask = 0x80 ushr (length % Byte.SIZE_BITS)
        val (lower, upper) = exclusions.partition { (it.address.address[byteIndex].toInt() and bitMask) == 0 }
        addComplement(network, length + 1, lower)
        val upperNetwork = network.copyOf()
        upperNetwork[byteIndex] = (upperNetwork[byteIndex].toInt() or bitMask).toByte()
        addComplement(upperNetwork, length + 1, upper)
    }
}
