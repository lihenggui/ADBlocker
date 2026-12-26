# ADBlocker

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

[English](README.md) | 简体中文 | [Русский](README.ru.md)

> 本文译自英文版 README。如内容有出入，以英文版为准。

ADBlocker 可以拦截 Android 应用里的广告和跟踪器，浏览器也包括在内。它使用 EasyList、uBlock Origin、AdGuard 等浏览器广告拦截工具的过滤列表，有没有 root 都能用。

过滤哪些应用由你决定。过滤在设备上完成，ADBlocker 不发送遥测数据。

<p>
  <img src="android/feature/overview/impl/src/test/screenshots/Overview_phone_zh.png" width="200" alt="概览：过滤状态和今日拦截的请求">
  <img src="android/feature/apps/impl/src/test/screenshots/AppsAll_phone_zh.png" width="200" alt="应用：每个应用旁都有一个开关">
  <img src="android/feature/filters/impl/src/test/screenshots/Filters_phone_zh.png" width="200" alt="规则：已订阅的过滤列表及其规则数量">
  <img src="android/feature/activity/impl/src/test/screenshots/Activity_phone_zh.png" width="200" alt="活动：录制结果中被拦截和放行的请求">
</p>

## 选 VPN 模式还是 root 模式？

设备没有 root，就用 VPN 模式，不必为了 ADBlocker 去 root。设备已经 root 并且满足条件，ADBlocker 就会使用 root 模式。模式可以在 **设置** 中更改。从 root 模式换回 VPN 模式时，root 模式会连同其中的设置一起移除，请先导出配置。

| | VPN 模式 | root 模式 |
| --- | --- | --- |
| 要求 | Android 10 或更高版本 | root 权限、Android 12 或更高版本、GKI 内核（5.10 或更高） |
| 拦截广告和跟踪域名 | 所有已过滤的应用 | 所有已过滤的应用 |
| 按网址拦截单个广告，并隐藏广告留下的空白 | Chrome 等接受自装证书的应用 | 大多数应用，少数只认自己证书的除外 |
| 与其他 VPN 应用同时使用 | 不可以，但能通过 SOCKS5 或 HTTP 代理联网 | 可以 |
| 系统里的流量统计 | 算在 ADBlocker 名下 | 算在各个应用名下 |

两种模式都需要 64 位设备（`arm64` 或 `x86_64`）。root 模式不修改 `/system`。如果它意外停止，应用会照常联网，只是不再过滤。

## 安装

1. 从 [Releases](https://github.com/lihenggui/ADBlocker/releases) 下载其中一个文件：
   - `adblocker-<version>.apk`：适合大多数人，有没有 root 都可以，像普通应用一样安装。
   - `adblocker-<version>.apk.zip`：内容完全相同，供 KernelSU、Magisk 和 APatch 刷入。想在 root 管理器的模块列表里看到 ADBlocker，就选这个。KernelSU 刷入后立即生效，Magisk 和 APatch 需要重启。如果刷入后没有出现应用，请去掉文件名末尾的 `.zip`，再作为 APK 安装。
2. 打开 ADBlocker，按提示完成设置。要用 root 模式，请在 root 管理器中授予 root 权限。
3. 选择要过滤的应用。通用列表和适合当前语言、地区的列表已经选好。
4. 使用 VPN 模式时，在系统弹窗中允许 VPN 连接。之后过滤就会开始，不用重启。

想确认是否生效，请打开 **概览**。这里会显示过滤是否正在运行，如果有列表还没下载，可以点 **立即下载**。已过滤的应用请求广告或跟踪器时，**今天已拦截** 的数字就会增加。

在 VPN 模式下，安装证书之前，HTTPS 只能按域名过滤。如果还想在 Chrome 等接受证书的应用里按网址过滤，请打开 **设置 › 设置 HTTPS 过滤**。安装前请先看看[证书有什么作用](#隐私与安全)。

在 MIUI 和 HyperOS 上，请在 ADBlocker 询问时允许它读取应用列表，否则它看不到大部分应用。

## 常见问题

### 为什么还有广告？

1. 在 **应用** 里确认这个应用正在过滤。如果 **设置 › 过滤范围** 选的是 **用户应用**，就不包含系统预装的应用，很多手机自带的 Chrome 就属于预装。这时请改选 **全部应用**，或选 **选定应用** 并打开它的开关。
2. 彻底关闭应用再打开。它显示的可能是之前已经加载好的广告。
3. 在 VPN 模式下，大多数应用的 HTTPS 只能按域名过滤。如果是 Chrome，请按上文设置 HTTPS 过滤，网页上广告留下的空白也会一起隐藏。
4. 在 **规则** 里看看有没有其他合适的列表，比如针对你所用语言的列表。

有些广告和正常内容来自同一个地址，无法拦截。如果某个广告本该被拦截却还在，请[提交 issue](https://github.com/lihenggui/ADBlocker/issues)，并写明应用名称或网页地址。

### 某个应用用不了了

在 **应用** 里打开它，暂停过滤一小时再试。如果恢复正常，可以只对它关闭 **HTTPS 过滤** 或 **隐藏页面元素**，或者不再过滤这个应用。想找出是哪条规则造成的，请先恢复过滤，在 **活动** 中开始录制，再重复刚才出问题的操作。后续步骤详见[使用指南](docs/guide.zh-CN.md#查看拦截了什么)。

### 过滤停了

在 root 模式下，点 **概览** 里的 **启动** 或 **重新开启**。如果没用，点 **设置 › 重启过滤服务**。刷入过模块的话，还要确认它在 root 管理器中已启用。如果每次重启设备后都会停，请在系统设置里允许 ADBlocker 自启动。仍然无法启动时，请提交 issue，并附上 **设置 › 导出日志** 得到的文件。

在 VPN 模式下，点 **概览** 里的 **重新连接**。启动其他 VPN 应用会让 ADBlocker 停止，因为 Android 同一时间只能运行一个 VPN。如果是系统在后台停掉了它，请在 **概览** 中点 **允许后台运行**，或打开 **设置 › 始终开启的 VPN**。

### 能和其他 VPN 或代理一起用吗？

root 模式可以。它不占用系统 VPN，Clash Meta 等应用的分应用规则也照常生效。但要关掉 VPN 应用附带的 HTTP 代理，否则 Chrome 等应用会直接连接这个代理，ADBlocker 无法过滤经过它的流量。在 Clash Meta 安卓版中，先停止运行，再到 **设置 › 网络** 关闭 **系统代理**。

VPN 模式请在 ADBlocker 的 **设置 › 出站代理** 中填写代理。

### 需要 LSPosed 或 Vector 吗？

不需要。只有在 root 模式下遇到只认自己证书的应用时，它才有用。详见[拒绝证书的应用](docs/guide.zh-CN.md#拒绝证书的应用)。

### 费电吗？

按网址过滤要在设备上解密流量再重新加密，比按域名过滤更耗电。可以只对某个应用关闭，也可以全部关闭。VPN 模式还要处理已过滤应用的每一个数据包。

## 更新和卸载

更新时，直接安装新版 APK 覆盖旧版，再打开一次 ADBlocker。如果当初是刷入模块，也可以刷入新版 `.apk.zip`。

卸载应用之前：

- root 模式：点 **设置 › 移除 root 模式**，证书、私钥和所有数据都会删除。如果是刷入的模块，则要在 root 管理器中移除并重启。
- VPN 模式：如果安装过证书，点 **设置 › 移除证书**，再到系统设置中将它移除，否则证书会一直留在系统里。

如果 root 模式是由应用启用的，忘记移除就卸载了应用，过滤会在大约一分钟内停止。使用 KernelSU、Magisk 或 APatch 时，残留文件会在下次重启时删除。使用其他 root 方案时，这些文件会留在设备上，其中包括证书的私钥。如果是刷入的模块，在 root 管理器中移除之前，它会一直过滤。

## 隐私与安全

按域名拦截时，ADBlocker 不会解开加密连接，只能看到应用连接了哪个服务器。

按网址过滤 HTTPS 则需要解密。ADBlocker 会在设备上解密已过滤应用的 HTTPS 流量，检查后重新加密，再发给真正的服务器，并会验证服务器的证书。为此它使用自己的证书，私钥在设备上生成，不会离开设备。对于这些连接，浏览器会跳过一部分自身的安全检查。

AdGuard 排除列表中的网站会保持加密，其中包括许多银行和支付服务，除非你自己取消某一项排除。列表不可能涵盖所有敏感网站，你可以自行添加。如果完全不想解密，请在 **设置** 中关闭 **按网址过滤**。

默认情况下，日志不包含你访问过的网站。ADBlocker 会在设备上记住，它的证书在哪些网站上被应用拒绝过。更多细节以及如何报告漏洞，请看 [SECURITY.md](SECURITY.md)。

## 做不到的事

- 应用拒绝证书时，无法按网址过滤它的 HTTPS，只能按域名过滤。
- 如果你在 Android 的“私人 DNS”中指定了服务商，或者应用使用 ADBlocker 无法读取的加密 DNS，这些查询不会被过滤。
- 无法保留 QUIC 连接。ADBlocker 会拒绝 QUIC，让应用改用可以过滤的连接。少数必须使用 QUIC 的应用可能连不上网。
- root 模式不支持系统的其他用户，但支持工作资料。

## 了解更多

- [使用指南](docs/guide.zh-CN.md)：逐个介绍所有功能
- [过滤规则](docs/filter-rules.md)（英文）：写给想自己编写规则的人
- [工作原理](docs/how-it-works.md)（英文）：整体设计
- [命令行](docs/command-line.md)（英文）：root 模式的 `abd` 命令
- [CONTRIBUTING.md](CONTRIBUTING.md)（英文）：编译、测试和代码规范

欢迎反馈问题和提交 Pull Request，也欢迎母语使用者改进[翻译](docs/translations.md)。ADBlocker 目前支持 13 种语言。参与时请遵守[行为准则](CODE_OF_CONDUCT.md)。

## 许可证

Copyright (C) 2026 Mercury Li

本程序是自由软件，依据自由软件基金会发布的 GNU 通用公共许可证第 3 版发布，可按该许可证的条款再分发或修改。详情见 [LICENSE](LICENSE)。

过滤列表和 [AdGuard HTTPS 排除列表](https://github.com/AdguardTeam/HttpsExclusions)均从各自的维护者处下载。AdGuard 在 [`package.json`](https://github.com/AdguardTeam/HttpsExclusions/blob/master/package.json) 中声明排除列表采用 MIT 许可证。上游署名和随版本附带的许可证材料见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
