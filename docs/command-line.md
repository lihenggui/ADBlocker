# Command line

The app covers normal use. For scripts, root mode also has the command `abd`,
which you run in a root shell. Its location depends on how root mode was
installed:

- by the app: `/data/adb/adblocker_direct/bin/abd`
- in a root manager: `/data/adb/modules/adblocker/bin/abd`

Run `abd` without arguments to list the commands. Most accept `--json`. For
example:

```sh
abd status
abd app add com.example.news
abd app pause com.example.news --minutes 15
abd list add https://example.org/list.txt
abd update
abd check --app com.example.news https://news.example/ads/banner
```

`abd update` connects as root when run directly in a root shell. Updates
started from the app default to the app's network access unless turned off in
Settings.

`abd rules preview --json` and `abd temporary --json` read one JSON command from
standard input. See the [input of a rule
preview](../testdata/protocol/rules-preview-input.json).

## Work apps and shared UIDs

Put the serial number of the profile before the package of a work app, as in
`abd app add 10:com.example.news`. `abd app profiles --json` prints the serial
numbers, which can differ from Android's user IDs.

For a group with a shared UID, use the package of any member or the name of the
group, as in `abd app pause 10:@com.example.shared --minutes 15`.

## Files

These files in `/data/adb/adblocker` can be edited by hand. Afterwards run
`abd update` if you changed which lists are used, or `abd reload` for the rest.

- `sources`: subscribed lists, one address per line. Without this file, the
  default lists are used. A default list that is missing from the file stays on.
  Put `#` before its address to turn it off.
- `exclusion-sources`: lists of hosts that are never decrypted, one address per
  line. An update adds missing built-in lists. If the file is empty, nothing is
  decrypted.
- `https-exclusions`: your own HTTPS exclusions, `host` or `!host`, one per
  line.
- `rules/*.txt`: your own rules.
