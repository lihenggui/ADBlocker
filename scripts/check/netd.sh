# SPDX-License-Identifier: GPL-3.0-only
#
# Copyright (C) 2026 Mercury Li
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License version 3 as
# published by the Free Software Foundation.
#
# This program is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
# GNU General Public License for more details.
#
# You should have received a copy of the GNU General Public License
# along with this program. If not, see <https://www.gnu.org/licenses/>.

# Sourced by check-device.sh. Called with the check app selected and URL
# filtering off: the daemon installs its rules again after Android deleted
# them. A restart of netd does that, but takes the whole framework down with
# it. This deletes the same rules alone.

# A routing constant of TCP capture, from the source that owns it.
route_number() {
    local number
    number=$(sed -n "s/^const $1: &str = \"\([0-9]*\)\";$/\1/p" abd/src/rules.rs)
    [[ $number =~ ^[0-9]+$ ]] || die "could not read $1 from abd/src/rules.rs"
    printf '%s\n' "$number"
}

# What netd deletes of ours as it starts: the jumps from mangle OUTPUT and
# the routing rules.
rules_netd_deletes() {
    adb shell "
        for tool in iptables ip6tables; do
            \$tool -w 5 -t mangle -S OUTPUT | grep -E -- '-j ($selector_chain|$dns_out_chain)\$' | sed \"s/^/\$tool /\"
        done
        for family in -4 -6; do
            ip \$family rule show | grep -E 'lookup ($1|$dns_table) *\$' | sed \"s/^/\$family /\"
        done" | tr -d '\r' | sort
}

# The packets TPROXY has delivered to the daemon.
delivered_packets() {
    adb shell "for tool in iptables ip6tables; do \$tool -w 5 -t mangle -L $proxy_chain -v -n -x 2>/dev/null; done; true" |
        awk '/TPROXY/ { packets += $1 } END { print packets + 0 }'
}

repairs() {
    adb shell "grep -c 'rules: Android deleted them' $DATA/abd.log; true" | tr -d '\r'
}

check_rules_come_back() {
    local blocked=$1 table pref before left after daemon packets repaired attempt
    # The daemon looks two seconds after its own last change as well. Past
    # that, only the deletion can make it look.
    sleep 4
    table=$(route_number TABLE)
    pref=$(route_number PREF)
    before=$(rules_netd_deletes "$table")
    [[ $before == *"-j $selector_chain"* && $before == *"lookup $table"* && $before == *"lookup $dns_table"* ]] ||
        die "the rules to delete are not there"
    daemon=$(adb shell "cat $DATA/abd.pid" | tr -d '\r')
    [[ $daemon =~ ^[0-9]+$ ]] || die "the module is not running"
    repaired=$(repairs)
    # Held, so that it repairs nothing before what is left was read.
    dns_held=$daemon
    adb shell "kill -STOP $daemon
        for tool in iptables ip6tables; do
            \$tool -w 5 -t mangle -S OUTPUT | grep -E -- '-j ($selector_chain|$dns_out_chain)\$' |
                sed 's/^-A/-D/' | while read -r rule; do \$tool -w 5 -t mangle \$rule; done
        done
        for family in -4 -6; do
            while ip \$family rule del pref $dns_pref lookup $dns_table; do :; done
            while ip \$family rule del pref $pref lookup $table; do :; done
        done" >/dev/null 2>&1 || true
    left=$(rules_netd_deletes "$table") || left="unreadable"
    adb shell "kill -CONT $daemon"
    dns_held=
    expect "the rules netd deletes are gone" "" "$left"
    for ((attempt = 0; attempt < 15; attempt++)); do
        after=$(rules_netd_deletes "$table")
        [[ $after == "$before" ]] && break
        sleep 1
    done
    if [[ $after == "$before" ]]; then after="as before"; fi
    expect "the daemon installs the deleted rules again" "as before" "$after"
    expect "it is the same daemon" "$daemon" "$(adb shell "cat $DATA/abd.pid" | tr -d '\r')"
    await_quota 2
    packets=$(delivered_packets)
    expect "the app reaches an allowed host" "200 *" "$(fetch https://example.com/)"
    expect "the app's connections come to the daemon again" "[1-9]*" "$(($(delivered_packets) - packets))"
    expect "the app's lookups are filtered again" "resolved 0.0.0.0*" "$(look_up "$blocked")"
    # It looks once more four seconds after a repair.
    sleep 5
    expect "one repair is enough" "1" "$(($(repairs) - repaired))"
}
