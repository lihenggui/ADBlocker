# Guide

English | [简体中文](guide.zh-CN.md) | [Русский](guide.ru.md)

What each part of ADBlocker does. To install it, start with the
[README](../README.md#install).

## Choose which apps are filtered

**Settings › Filtering scope** has three choices:

- **Chosen apps** filters the apps you turn on. This is the default.
- **User apps** filters all personal apps you installed, including new ones.
  Apps that came with the device are left out.
- **All apps** filters all personal apps, including new ones and those that came
  with the device.

With the last two, use **Exclude** and **Include** in **Apps** for exceptions.
Work apps are always chosen one by one. ADBlocker itself and Android's system
services are never filtered.

Open an app to pause its filtering, or to turn off **HTTPS filtering** or **Hide
page elements** for that app alone. **Filtering details** shows what was blocked
and allowed in the last seven days and why connections stayed encrypted. One
connection can carry many requests, and counts take about 30 seconds to update.

## See what was blocked

**Activity** shows the requests of filtered apps while you record. Tap **Start
recording**, use the app, then open a request to see what happened to it and,
where known, which rule decided it. To look at recent requests without starting
a recording first, turn on **Recent activity buffer**. Both are kept in memory
only. Turning the buffer off clears it.

Depending on the request, you can:

- block its domain, or allow it for that app or for all apps
- run **Test current rules**, which checks the request again on the device
  without sending it. The result can differ if your rules changed since
- choose **Create rule** to set what the rule covers and which apps it applies to
- add a **Temporary exception**

Choose **DNS** to see lookups: the name, record type, transport, time and
result.

### Create a rule from a request

A rule can cover a domain with its subdomains, or one address and path. You can
also require up to three query parameters. None are selected at first, and long
or possibly private values are hidden. For a connection that was not decrypted,
the rule can only cover the domain. Check the rule before you save it, since
your rules can be exported.

A rule for one app applies to that app in every profile. If the app shares its
Android identity with others, the rule can only be made for all filtered apps.
**Test draft** checks the new rule against the request, and **Save rule**
becomes available when it matches. Other rules can still change the outcome.

### Temporary exceptions

A temporary exception lasts 5, 15 or 60 minutes and affects only the recorded
app and any apps that share its Android identity. It can allow one host, allow
one path, or stop decrypting a host while its domain rules stay in force. A host
does not include its subdomains. A path includes the scheme, host and port and
ignores the query.

The clock in **Activity** lists the exceptions and lets you end them early. They
also end when filtering stops. An app may need to reconnect before one takes
effect.

## Filter lists and your own rules

**Filters** has three tabs.

**Lists** holds your subscriptions. Setup suggests general lists and those for
your language and region. You can browse the built-in lists, add a list by its
address, or import a `.txt` file. Lists update in the background. In root mode, updates started from the app use
ADBlocker's network access by default so firewall and VPN rules for the app
apply without allowing root onto the network; turn off **Settings › Use app
network for updates** to download through root mode instead. If an update
fails, the previous copy stays in use, and you can open the list to see the
error and try again. AdGuard Base already includes EasyList, so you need only
one of them. A downloaded list can be up to 24 MiB, an imported list or your own
rules up to 16 MiB each, and everything that is enabled up to 64 MiB together.

**My rules** takes rules in uBlock Origin and AdGuard syntax. **Test a URL**
shows what the current rules do with an address in a given app.

**Exceptions** holds:

- trusted sites, which are neither blocked nor decrypted
- HTTPS exclusions, which are not decrypted but can still be blocked by domain.
  Enter `example.com` to add one. Enter `!example.com` to allow decrypting a
  site and its subdomains although a built-in exclusion covers them

You can also search the built-in HTTPS exclusions there.

## Filter HTTPS by URL

A domain rule blocks or allows a whole server. **URL filtering** looks at each
request, so a rule can block `news.example/ads/banner` and leave
`news.example/articles/today` alone. It is on by default and needs apps to trust
ADBlocker's certificate:

- In root mode, ADBlocker shows its certificate only to the filtered personal
  apps. You install nothing.
- In VPN mode, you install it under **Settings › Set up HTTPS filtering**.
  Chrome accepts it, but most other apps trust only Android's own certificates.

Where the certificate is not trusted, connections stay encrypted and are
filtered by domain. The same goes for sites on the exclusion lists and sites
with an Extended Validation certificate. Turn off **URL filtering** in
**Settings** to filter every app by domain only.

### Apps that reject the certificate

Some apps accept only their own certificate for a site. ADBlocker notices this
and filters those sites by domain. The app's page in **Apps** lists them under
**Domains that reject the certificate**.

In root mode with LSPosed or Vector, enable the ADBlocker module there once. Then
turn on **Let this app accept the certificate** on the app's page and allow it in
the notification. If the app is running, tap **Force stop** in the message that
appears, then open the app again. ADBlocker clears the list, tries those sites
again and filters them by URL if the app now accepts the certificate. This does
not work for every app. The switch is not shown for work apps, nor for apps that
share one Android identity. The app must also be filtered in **Apps**. If you
restart the app without **Force stop** and a site is still in the list, wait a
minute and restart it once more. Read the
[limits of HTTPS inspection](../SECURITY.md#limits-of-https-inspection) before
you do this for an app that handles sensitive data.

While an app has such domains, the switch is also in **Settings** under **Domains
that reject the certificate**. To choose several apps at once, tap **Let apps
accept the certificate** there. To undo this later, turn the switch off on the
app's page and restart the app.

## Pages, privacy and userscripts

**Hide page elements** removes ads and empty ad spaces from web pages that
ADBlocker can decrypt. It is on by default.

**Stealth protection** under **Settings › Privacy & scripts** has five switches,
all off by default. They need **URL filtering** and work on unencrypted pages
and on those ADBlocker can decrypt. They hide the `Referer` from other sites,
remove common tracking parameters from addresses, remove Chrome's
`X-Client-Data` header, send the `Sec-GPC` and `DNT` privacy signals, and block
third-party cookies. Some sites need third-party cookies or the `Referer` to
sign you in.

Under **Userscripts** in the same section you can import `.user.js` files. They
run on matching pages that ADBlocker can decrypt, need **Hide page elements** to
be on, and support the grants `none`, `unsafeWindow`, `GM_addStyle` and
`GM_info`.

## DNS

ADBlocker filters the ordinary DNS lookups of filtered apps with the same domain
rules. Under **Settings › DNS** you can:

- send allowed lookups over DNS-over-TLS or DNS-over-HTTPS, to a preset or your
  own server. By default they go to your network's DNS server
- choose the answer for blocked names: `0.0.0.0`, `NXDOMAIN` or `REFUSED`
- turn on **Uncloak CNAME trackers**, which blocks trackers that hide behind a
  subdomain of the site you visit
- in root mode, turn on **Block direct Private DNS (TCP port 853)**, so that
  Android's automatic Private DNS falls back to lookups ADBlocker can filter. If
  you set a Private DNS provider yourself, filtered apps can no longer look up
  names

In VPN mode, an app that sends ordinary lookups on port 53 to a DNS server of
its own choice is filtered too, but its allowed lookups still go to that server
without encryption.

## Outbound proxy in VPN mode

**Settings › Outbound proxy** sends the filtered traffic through a SOCKS5 or
HTTP CONNECT proxy, on the device or elsewhere. You can set a user name and
password and list addresses that bypass the proxy. Local and private addresses
always do. SOCKS5 can also carry UDP. Filter lists are downloaded through the
proxy too, which helps where a network blocks their servers.

If you turn on Android's "Block connections without VPN", the filtered apps have
no network while ADBlocker's VPN is stopped.

## Pause, tile and widget

**Overview** pauses all filtering for 15 minutes, for an hour or until you
resume it. The Quick Settings tile and the home screen widget pause it until you
resume it, and can start the VPN. The widget also shows today's blocked count
and, at its largest size, the last seven days.

## Back up your settings

**Settings › Export settings** saves your settings, app choices, lists, rules,
trusted sites, HTTPS exclusions, DNS settings and privacy switches to a file.
**Import settings** restores them. Apps that are not installed are skipped.
Import your own list files again and choose your work apps again, since neither
is restored. The file does not contain the certificate's key, proxy settings,
userscripts, pauses or statistics.

## Work profiles and shared identities in root mode

Work apps appear in **Apps** with a briefcase and have their own switches,
pauses and counts. Domain filtering works without further setup. For URL
filtering, export the certificate from the work app's HTTPS setup and have the
administrator of the profile install it. The app must also accept such
certificates. See [work profiles](../SECURITY.md#work-profiles).

Some apps share one Android identity (a shared UID). Android does not tell their
connections apart, so they share one switch, pause and record of activity. Apps
that join the group later follow the same setting.

## Language

ADBlocker follows the system language. On Android 13 or later you can choose
another one for it under Android's "App languages".

## Technical limits

- Unencrypted HTTP is filtered on port 80, for HTTP/1.
- Compressed pages and responses are changed up to 2 MiB. Larger ones pass
  through as they are.
- Android can answer an app from its DNS cache with a result another app
  received.
- In root mode, all UDP traffic of filtered apps to port 443 is refused, whether
  or not it is QUIC. In VPN mode, recognized QUIC connections are refused on any
  port, unless a rule allows the address.
- Rules for IP addresses (`$network`) cover TCP on ports 80 and 443 in root
  mode, and TCP and UDP on all ports in VPN mode, except lookups sent to the
  VPN's own DNS server.
- In VPN mode, ADBlocker connects to a server before it learns the host name. If
  a rule blocks the host, it closes the connection without sending the app's
  data.

[Filter rules](filter-rules.md) lists the supported rule types and the
lists that may use the more powerful ones.

## Where data is stored

Root mode keeps its data in `/data/adb/adblocker`, which only root can read. VPN
mode keeps it in the app's private storage.
