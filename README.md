# ADBlocker

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

English | [简体中文](README.zh-CN.md) | [Русский](README.ru.md)

ADBlocker blocks ads and trackers in Android apps, browsers included. It uses
the same filter lists as browser ad blockers, such as EasyList, uBlock Origin
and AdGuard, and works with or without root.

You choose which apps are filtered. The filtering happens on your device, and
ADBlocker sends no telemetry.

<p>
  <img src="android/feature/overview/impl/src/test/screenshots/Overview_phone.png" width="200" alt="Overview: filtering status and requests blocked today">
  <img src="android/feature/apps/impl/src/test/screenshots/AppsAll_phone.png" width="200" alt="Apps: a switch for each app">
  <img src="android/feature/filters/impl/src/test/screenshots/Filters_phone.png" width="200" alt="Filters: subscribed lists and their rule counts">
  <img src="android/feature/activity/impl/src/test/screenshots/Activity_phone.png" width="200" alt="Activity: recorded requests, blocked and allowed">
</p>

## VPN mode or root mode?

If your device is not rooted, use VPN mode. You do not need to root it for
ADBlocker. On a rooted device ADBlocker uses root mode if the device supports
it. You can change the mode in **Settings**. Going back from root mode to VPN
mode removes root mode with its settings, so export them first.

| | VPN mode | Root mode |
| --- | --- | --- |
| Needs | Android 10 or later | Root access, Android 12 or later, and a GKI kernel (5.10 or later) |
| Blocks ad and tracker domains | In every filtered app | In every filtered app |
| Blocks single ads by URL and hides empty ad spaces | In Chrome and other apps that accept a certificate you install | In most apps. Some accept only their own certificate |
| Works beside another VPN app | No, but it can connect through a SOCKS5 or HTTP proxy | Yes |
| Data usage in Android's settings | Counted under ADBlocker | Counted under each app |

Both modes need a 64-bit device (`arm64` or `x86_64`). Root mode does not change
`/system`. If it stops unexpectedly, apps connect as usual, without filtering.

## Install

1. Download one file from
   [Releases](https://github.com/lihenggui/ADBlocker/releases):
   - `adblocker-<version>.apk` is right for most people, with or without root.
     Install it like any other app.
   - `adblocker-<version>.apk.zip` is the same package for KernelSU, Magisk and
     APatch. Flash it if you want ADBlocker in your root manager's module list.
     KernelSU applies it at once, Magisk and APatch after a restart. If the app
     does not appear, remove `.zip` from the file name and install it as an APK.
2. Open ADBlocker and follow the setup. For root mode, grant root access in your
   root manager.
3. Choose the apps to filter. General lists and those for your language and
   region are already selected.
4. In VPN mode, allow the VPN when Android asks. Filtering then starts without a
   restart.

To check that it works, open **Overview**. It says whether filtering is on, and
offers **Download now** if a list is missing. **Blocked today** goes up when a
filtered app asks for an ad or a tracker.

In VPN mode, ADBlocker filters HTTPS by domain until you install its
certificate. To also filter it by URL in Chrome and other apps that accept it,
open **Settings › Set up HTTPS filtering**. Read [what the certificate
does](#privacy-and-security) first.

On MIUI and HyperOS, allow ADBlocker to read the list of installed apps when it
asks. Otherwise it cannot see most of your apps.

## Common questions

### I still see ads

1. Check that the app is filtered in **Apps**. If **Settings › Filtering scope**
   is set to **User apps**, apps that came with the device are left out, which
   often includes Chrome. Choose **All apps**, or **Chosen apps** and turn the
   app on yourself.
2. Close the app completely and open it again. It may be showing ads it had
   already loaded.
3. In VPN mode, HTTPS in most apps can only be filtered by domain. For Chrome,
   set up HTTPS filtering as described above. It also hides the empty spaces
   that blocked ads leave on web pages.
4. Look for more lists in **Filters**, for example for your language.

Some ads cannot be blocked because they come from the same address as the
content you want. If an ad should be blocked and is not, [open an
issue](https://github.com/lihenggui/ADBlocker/issues) with the name of the app
or the address of the page.

### An app stopped working

Open the app in **Apps**, pause its filtering for an hour and try again. If that
helps, turn off only **HTTPS filtering** or **Hide page elements** for it, or
leave the app unfiltered. To find the rule that breaks it, resume filtering,
start a recording in **Activity** and repeat what failed. The guide explains
[what you can do from there](docs/guide.md#see-what-was-blocked).

### Filtering stopped

In root mode, tap **Start** or **Turn on again** in **Overview**. If that does
not help, choose **Settings › Restart filtering service**, and check that your
root manager has the module enabled if you flashed it. If it stops after every
restart, let ADBlocker start automatically in your device's settings. If it
still does not start, open an issue and attach the file from **Settings › Export
logs**.

In VPN mode, tap **Reconnect** in **Overview**. Starting another VPN app stops
ADBlocker, because Android runs one VPN at a time. If Android stops it in the
background, tap **Allow background use** in **Overview**, or turn on **Settings
› Always-on VPN**.

### Can I use another VPN or a proxy?

In root mode, yes. ADBlocker leaves Android's VPN free, and the rules of apps
such as Clash Meta still see which app each connection belongs to. If the VPN
app adds an HTTP proxy of its own, turn that proxy off. Otherwise Chrome and
other apps connect to it directly, and ADBlocker cannot filter what goes
through it. In Clash Meta for Android, stop Clash first, then turn off **System
Proxy** in **Settings › Network**.

In VPN mode, set your proxy in ADBlocker under **Settings › Outbound proxy**.

### Do I need LSPosed or Vector?

No. It only helps with apps that accept no certificate but their own, and only
in root mode. See [apps that reject the
certificate](docs/guide.md#apps-that-reject-the-certificate).

### Does it use much battery?

Filtering by URL takes more work than filtering by domain, because ADBlocker
decrypts and encrypts the traffic again. You can turn it off for one app or for
all of them. VPN mode also handles every packet of the filtered apps.

## Update and uninstall

To update, install the new APK over the old one and open ADBlocker once. If you
flashed the module, you can flash the new `.apk.zip` instead.

Before you uninstall the app:

- In root mode, choose **Settings › Remove root mode**. This deletes the
  certificate, its key and all data. If you flashed the module, remove it in
  your root manager and restart instead.
- In VPN mode, if you installed the certificate, choose **Settings › Remove the
  certificate** and remove it in Android's settings. Android keeps it otherwise.

If you forget and the app had set up root mode, filtering stops within about a
minute. KernelSU, Magisk and APatch delete the remaining files at the next
restart. With other root solutions they stay on the device, including the
certificate's key. A flashed module keeps filtering until you remove it in your
root manager.

## Privacy and security

Blocking by domain does not open encrypted connections. ADBlocker only sees
which server an app contacts.

Filtering HTTPS by URL does. ADBlocker decrypts the HTTPS traffic of filtered
apps on your device, checks it, and encrypts it again to the real server, whose
certificate it verifies. For this it uses its own certificate, whose key is
created on your device and never leaves it. Browsers skip some of their own
checks on these connections.

Sites on AdGuard's exclusion lists, such as many banks and payment services,
stay encrypted unless you override an entry. The lists cannot cover every
sensitive site, and you can add your own. To decrypt nothing at all, turn off
**URL filtering** in **Settings**.

By default, the logs do not contain the sites you visit. ADBlocker remembers on
your device which sites reject its certificate. [SECURITY.md](SECURITY.md) has
the details and says how to report a vulnerability.

## What it cannot do

- Filter HTTPS by URL in apps that reject the certificate. It is filtered by
  domain.
- Filter lookups sent to a provider you set under Private DNS in Android, or to
  an app's own encrypted DNS that ADBlocker cannot read.
- Keep QUIC connections. ADBlocker refuses them so that apps fall back to a
  connection it can filter. The few apps that need QUIC may not connect.
- Filter secondary users in root mode. Work profiles are supported.

## Learn more

- [Guide](docs/guide.md): every feature, screen by screen
- [Filter rules](docs/filter-rules.md): for people who write their own rules
- [How it works](docs/how-it-works.md): the design
- [Command line](docs/command-line.md): `abd`, for root mode
- [CONTRIBUTING.md](CONTRIBUTING.md): building, tests and conventions

Bug reports and pull requests are welcome, and so are corrections to the
[translations](docs/translations.md) from native speakers. ADBlocker is
available in 13 languages. Please follow the [Code of
Conduct](CODE_OF_CONDUCT.md).

## License

Copyright (C) 2026 Mercury Li

This program is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License version 3 as published by the Free
Software Foundation. See [LICENSE](LICENSE).

Filter lists and [AdGuard HTTPS
exclusions](https://github.com/AdguardTeam/HttpsExclusions) are downloaded from
their maintainers. AdGuard declares the exclusions project under MIT in its
[`package.json`](https://github.com/AdguardTeam/HttpsExclusions/blob/master/package.json).
See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for upstream attributions
and license materials distributed with releases.
