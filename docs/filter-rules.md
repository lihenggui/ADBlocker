# Filter rules

ADBlocker reads the filter syntax of uBlock Origin and AdGuard. This page is for
people who write rules or want to know what a list can do. It describes the
rules whose behavior is particular to ADBlocker. Add your own in **Filters › My
rules**. **Test a URL** there shows whether a request would be blocked or
allowed, but does not try rules that change requests or pages. [How it
works](how-it-works.md#filtering) explains how the engine decides which page a
request belongs to and what kind of resource it asks for.

Rules that block or allow a whole host and `$network` rules also work with **URL
filtering** off and where HTTPS stays encrypted. All others need **URL
filtering** and either plain HTTP or an HTTPS connection that ADBlocker can
decrypt.

## Who can use which rule

| Rules | Who can use them |
| --- | --- |
| Blocking rules and exceptions, `$app`, `$denyallow`, `$network`, `$redirect`, `$cookie`, `$csp`, `$removeparam` | Any list and your own rules |
| Element hiding, procedural filters, CSS rules, HTML filtering, ordinary scriptlets | Any list and your own rules |
| `$replace`, `$jsonprune`, `$hls`, `$removeheader`, `$urltransform` | Your own rules, AdGuard Base, AdGuard Chinese, AdGuard Mobile Ads, AdGuard Tracking Protection, uBlock filters and their Privacy and Badware risks lists |
| AdGuard JavaScript rules (`#%#`) | Your own rules, AdGuard Base, AdGuard Chinese, AdGuard Mobile Ads |
| Privileged scriptlets | AdGuard Base, AdGuard Chinese, AdGuard Mobile Ads, uBlock filters and their Privacy and Badware risks lists |

A list has these permissions only when ADBlocker downloads it from the address
in the built-in catalog. A copy that you add from another address or import as a
list does not. Everything in **My rules** has the permissions of your own rules,
also rules you import there from a file, so import only what you trust.
[SECURITY.md](../SECURITY.md#changing-requests-and-text-responses) says what
these rules could do to a page.

## Limit a rule to apps or hosts

A rule can name the apps it is for with AdGuard's `$app=` option. Entries
separated by `|` can be package names, prefixes ending in `*`, or regular
expressions enclosed in `/`. Names and prefixes ignore ASCII case. Regular
expressions search the package name as written and are case-sensitive by
default. Escape `/`, `$`, `,`, and `|` in an expression with a backslash. Prefix
every entry with `~` to exclude matching apps. `||ads.example^$app=com.reader`
blocks the host in that app only, and `$app=~com.reader` in every app but that
one. An exception with the option allows in the named apps what a rule for every
app blocks. These rules apply to lookups, to connections that stay encrypted and
to decrypted requests alike. A blocking rule that names both an app and a page
is left out. A response rule can match both. The apps of a shared UID are not
told apart, and no rule for apps applies to them.

A rule with `$denyallow=` applies only when the request goes to a host outside
the list of domains in the option. The list covers each domain and its
subdomains. `$domain=` still names the pages the rule is for. An option made up
entirely of underscores is ignored. It can appear anywhere in a rule's option
list.

## Match an address

AdGuard's `$network` rules match the remote IP address and optionally its port.
Exact addresses use brackets for IPv6 and accept a leading `|` or `||` and a
trailing `^`. Slash-delimited regular expressions match either the address alone
or the address with its port. For example, an IPv6 endpoint is searched as
`[2001:db8::1]` and `[2001:db8::1]:443`. A rule may also use `$app` and
`$important`. An important block wins over an exception, which otherwise
bypasses further filtering. The engine checks the address before reading from
the app, including when URL filtering is off. DNS queries still use the host
rules.

## Answer a blocked request

A blocked request with a matching `$redirect` or `$redirect-rule` that names a
bundled resource gets a local `200` response with that resource. The engine
counts it as blocked. A request blocked without a substitute gets an empty `403`
response. A whole-host block refuses the connection before the engine reads a
request.

## Change a response

A `$replace` rule searches the text of a response with a regular expression and
substitutes the replacement for each match. With URL filtering on, a matching
`$replace` rule takes precedence over request-level blocks. A matching
`$jsonprune` rule removes items from a JSON or JSONP response and leaves request
blocking in effect. A matching `$hls` rule removes segments from a UTF-8 HLS
playlist by URL or tag. It removes a segment's tags when none of the segments
they apply to remain. If removing a segment would change the next segment's
implicit byte offset, the engine writes that offset explicitly. If it cannot
determine the offset, it forwards the playlist as received. The engine applies
`$jsonprune`, HTML filtering, `$hls`, and `$replace` in that order, then inserts
cosmetic styles, scripts, and any matching local userscripts. The inferred
resource type also applies to response rules. Responses carrying
`Cache-Control: no-transform` skip decompression, body rewriting, cosmetic
injection, and userscript injection. The engine can rewrite an eligible text
response up to 2 MiB (plain or transparently decompressed from `gzip`,
`deflate`, or `br`, failing open to the original compressed response if a size,
time, or concurrency bound is hit). It takes these rules from the user's custom
rules and catalog lists marked as trusted for response rules.

## Remove headers

A `$removeheader=header-name` rule removes all values of a named response
header. Use `$removeheader=request:header-name` to remove it from the forwarded
request instead. Header names are case-insensitive. The engine uses the
request's type for request headers and the final verdict's type for response
headers. It removes response headers before body rewriting and cosmetic
filtering. For header-only rules, the engine streams the body as received.
Protocol upgrades and `101` responses keep their headers. Header removal uses
the same trusted sources as text response rewriting.

An exception such as `@@||example.org^$removeheader` disables all header
removals for matching URLs. Adding a value to the exception limits it to that
header and direction. The `$document` and `$urlblock` page exceptions also
disable header removal.

## Change the address of a request

A `$urltransform` rule from the same trusted sources can change the path and
query of an allowed request before it is sent. The engine matches the changed
URL again for blocking and response changes. A rule that changes the scheme,
host, or port of a GET or HEAD request sends the app an empty `307` redirect
with `Cache-Control: no-store`. The app opens any new connection itself. The
engine counts and reports the redirect as a block and uses the original URL in
the recording.

A `$removeparam=name` rule strips populated values of a case-sensitive query
parameter on GET, HEAD, OPTIONS and POST requests. Any list can supply one.
Without a resource type qualifier the rule applies to documents. Names can use
ASCII letters, digits, hyphens and underscores. `@@...$removeparam=name`
preserves that parameter. The `$document` and `$urlblock` exceptions preserve
the query. The engine applies matching URL transformations before matching and
removing parameters. It keeps same-origin changes on the existing connection and
judges the resulting URL before forwarding. The original URL appears in a live
recording.

## Remove or limit cookies

A `$cookie` rule from any list can remove cookies from allowed requests and
responses. Use `$cookie=name` for a case-sensitive cookie name or
`$cookie=/regexp/` for an expression over the name. A bare `$cookie` selects
every cookie. Escape commas and dollar signs in expressions. The engine removes
matching pairs from `Cookie` before sending the request and matching
`Set-Cookie` fields from the response head.

Add `;maxAge=seconds` to cap the remaining lifetime of matching `Set-Cookie`
fields. The engine uses the server's `Max-Age` or, when absent, the time until a
valid `Expires`. It removes `Expires` and writes the capped `Max-Age`. Expired
cookies receive zero seconds. Session cookies receive the rule's limit, floored
at zero. Add `;sameSite=strategy` to set `SameSite` to `Strict`, `Lax` or
`None`. Rules with either attribute leave request cookies alone. The engine
preserves malformed cookie fields and streams the body as received.
`@@...$cookie` exempts all cookies. `@@...$cookie=name` and
`@@...$cookie=/regexp/` exempt selected names. The `$document` and `$urlblock`
page exceptions also disable cookie rules.

## Add a Content Security Policy

With URL filtering on, any list can use `$csp=policy` to add a Content Security
Policy to an allowed document or frame. If the request type is unknown, the
policy is added when the response identifies itself as HTML. For example,
`||example.org^$csp=frame-src 'none'` blocks every frame on the page. A rule
with `$subdocument` applies only to frames. Matching policies are appended in
one response header field alongside the server's policies. `@@...$csp` disables
all matching policies and `@@...$csp=policy` disables the named policy. The
`$document` and `$urlblock` exceptions also disable the list policies. The
engine rejects reporting directives. When cosmetic filtering adds a style or
script, it handles each list policy in the same way as a server policy.

## Change the page

The rule reader maps compatible AdGuard `#%#//scriptlet(...)` calls and their
exceptions to the bundled scriptlets. It maps single CSS rule sets with `#$#` or
`#$?#` and their exceptions to style and removal actions. AdGuard `#%#`
JavaScript rules and `#@%#` exceptions require named domains and come from
marked lists or user rules. `$jsinject` disables scriptlets and JavaScript rules
on matching pages.

AdGuard `$$` rules and compatible uBlock Origin `##^` rules cut elements out of
the HTML on the document's own host in decrypted HTTPS and eligible plaintext
HTTP. They can match a tag, its attributes, its inner HTML, and a chain of
direct parents. The engine strips unsupported encodings from `Accept-Encoding`
when a rule applies to the host and transparently decompresses eligible `gzip`,
`deflate`, and `br` responses up to 2 MiB. It also checks responses labeled
`text/html` or `application/xhtml+xml` when the request type is unknown. `$@$`
and `#@#^` exceptions cancel the same selector on the domains they name.
`$content` and `$document` exceptions disable HTML filtering for the matching
page.

## Conditions in a list

The engine processes nested `!#if`, `!#else`, and `!#endif` in each list,
including custom rules. Conditions use `!`, `&&`, `||`, and parentheses.
`adguard`, `adguard_app_android`, `ext_ublock`, `env_mobile`, `env_chromium`,
and `cap_html_filtering` are true. `cap_user_stylesheet`, `false`, and all other
names are false. A malformed condition selects its else branch if present.
`abd rules check` reports unresolved active includes and malformed conditionals
with their line numbers in the checked text. Includes in custom rules remain
unresolved.
