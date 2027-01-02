#!/bin/sh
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

set -eu
cd "$(dirname "$0")/.."
fixture=$(mktemp -d)
trap 'rm -rf "$fixture"' EXIT

# Exercise the native entry points on a desktop JVM without Android services.
target_dir=${CARGO_TARGET_DIR:-target}
cargo build --locked -p abd-vpn --lib --target-dir "$target_dir"
library="$(cd "$target_dir" && pwd)/debug/libabd_vpn.so"
mkdir "$fixture/classes"
touch "$fixture/descriptor"
# A read-write FIFO can be polled like the VPN descriptor and stays idle.
mkfifo "$fixture/tunnel"
cat >"$fixture/Engine.java" <<'JAVA'
package li.mercury.adblocker.core.engine;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.cert.CertificateFactory;
import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;

public class Engine {
    private native long open(String dir, byte[][] roots, String[] localeTags, String timeZoneId, Callbacks callbacks);
    private native Result command(long handle, String[] args, byte[] input);
    private native long stream(long handle, String[] args, Sink sink);
    private native int start(long handle, int tunFd, boolean ipv6, String[] resolvers);
    private native boolean setDnsServers(long handle, String[] resolvers);
    private native void stop(long handle);
    private native void close(long handle);
    private native String openUpdateDialer();
    private native void closeUpdateDialer(long handle);

    public static void main(String[] arguments) throws Exception {
        System.load(arguments[0]);
        byte[] trustAnchor;
        try (var input = Files.newInputStream(Path.of(arguments[1]))) {
            trustAnchor = CertificateFactory.getInstance("X.509").generateCertificate(input).getEncoded();
        }
        Path work = Path.of(arguments[2]);
        var engine = new Engine();
        var callbacks = new Callbacks();
        String dir = work.resolve("state").toString();

        String[] localeTags = {"en-US", "en-KR"};
        String timeZoneId = "Asia/Shanghai";
        check(engine.open(dir, new byte[0][], localeTags, timeZoneId, callbacks) == 0, "no upstream roots");
        var unopened = engine.command(0, new String[]{"status", "--json"}, null);
        check(unopened.exit() == 1 && unopened.stdout().length == 0, "closed command status");
        check(new String(unopened.stderr(), StandardCharsets.UTF_8).equals("the engine is not open\n"), "closed command error");
        var sink = new Sink();
        check(engine.stream(0, new String[]{"watch", "--json"}, sink) == 0, "closed stream id");
        check(sink.calls == 1 && sink.exit == 1, "closed stream outcome");
        check(engine.start(0, -1, false, new String[0]) == 2, "negative descriptor");
        check(!engine.setDnsServers(0, new String[]{"192.0.2.53:53"}), "closed DNS update");

        engine.rejectDescriptor(0, 9, new String[0]);

        byte[][] roots = new byte[512][];
        Arrays.fill(roots, trustAnchor);
        engine.checkNullInputs(dir, roots, localeTags, timeZoneId, callbacks);
        long handle = engine.open(dir, roots, localeTags, timeZoneId, callbacks);
        check(handle != 0, "engine with usable upstream roots");
        try {
            check(engine.open(dir, roots, localeTags, timeZoneId, callbacks) == 0, "only one engine can be open");
            engine.rejectDescriptor(handle, 8, null);
            engine.rejectDescriptor(handle, 7, new String[0]);
            engine.rejectDescriptor(handle, 6, new String[]{null});
            expectRuntime(() -> engine.command(handle, null, null));
            expectRuntime(() -> engine.command(handle, new String[]{null}, null));
            expectRuntime(() -> engine.stream(handle, null, sink));
            expectRuntime(() -> engine.stream(handle, new String[]{"watch"}, null));
            var manyArgs = new String[512];
            Arrays.fill(manyArgs, "status");
            check(engine.command(handle, manyArgs, null).exit() == 2, "large argument array converted");
            String lists = engine.run(handle, "lists", "--json");
            check(lists.contains("easylistchina.txt"), "the time zone enables the Chinese defaults");
            check(lists.contains("koreanlist.txt"), "the secondary locale enables the Korean default");
            engine.run(handle, "app", "add", "com.example.news");
            check(callbacks.uidCalls > 0, "UID callback exercised");
            check(engine.run(handle, "status", "--json").contains("\"url_filtering\":true"), "URL filtering on by default");
            String apps = engine.run(handle, "app", "list", "--json");
            check(apps.contains("ca_not_installed") && callbacks.caCalls > 0, "CA callback failure stays encrypted");
            String state = Files.readString(Path.of(dir, "state"));
            check(state.contains("\"filtering_apps\":0"), "UID callback failure leaves no filtered apps");

            engine.run(handle, "scope", "all");
            check(callbacks.inventoryCalls > 0, "inventory callback exercised");
            check(!callbacks.lastUserAppsOnly, "all scope requests all personal apps");
            state = Files.readString(Path.of(dir, "state"));
            check(state.contains("\"filtering_apps\":0"), "inventory callback failure leaves no filtered apps");
            engine.run(handle, "scope", "user");
            check(callbacks.lastUserAppsOnly, "user scope requests user apps only");
            engine.run(handle, "scope", "chosen");
            engine.checkDnsUpdates(handle);
            engine.checkConcurrentClose(handle, callbacks);
        } finally {
            // A second close of the same ID must be harmless.
            engine.close(handle);
        }
        long reopened = engine.open(dir, roots, localeTags, timeZoneId, callbacks);
        check(reopened > handle, "reopening uses a fresh handle ID");
        engine.close(handle);
        try {
            engine.run(reopened, "status", "--json");
            check(engine.command(handle, new String[]{"status"}, null).exit() == 1, "old handle is still closed");
            check(!engine.setDnsServers(handle, new String[]{"192.0.2.53:53"}), "old handle rejects DNS updates");
        } finally {
            engine.close(reopened);
        }
        engine.checkUpdateDialer();
        System.out.println("Host JNI checks passed");
    }

    private void checkUpdateDialer() {
        String descriptor = openUpdateDialer();
        check(descriptor != null && descriptor.contains(" v1 abd-dial-"), "update dialer opens without engine handle");
        int space = descriptor.indexOf(' ');
        long dialerHandle = Long.parseLong(descriptor.substring(0, space));
        check(dialerHandle > 0, "positive update dialer handle");
        closeUpdateDialer(dialerHandle);
        // Closing an already closed handle must be harmless.
        closeUpdateDialer(dialerHandle);
    }

    private void checkNullInputs(String dir, byte[][] roots, String[] tags, String zone, Callbacks callbacks) {
        expectRuntime(() -> open(null, roots, tags, zone, callbacks));
        expectRuntime(() -> open(dir, null, tags, zone, callbacks));
        expectRuntime(() -> open(dir, new byte[][]{null}, tags, zone, callbacks));
        expectRuntime(() -> open(dir, roots, null, zone, callbacks));
        expectRuntime(() -> open(dir, roots, tags, null, callbacks));
        expectRuntime(() -> open(dir, roots, tags, zone, null));
    }

    private static void expectRuntime(Runnable call) {
        try {
            call.run();
        } catch (RuntimeException expected) {
            return;
        }
        throw new AssertionError("null JNI input should raise a Java exception");
    }

    private void checkDnsUpdates(long handle) {
        String initial = "192.0.2.53:53";
        String next = "[fe80::53%4]:53";
        check(!setDnsServers(handle, new String[]{next}), "DNS update needs a running tunnel");
        check(start(handle, 5, false, new String[]{initial}) == 0, "start with virtual DNS");
        try {
            check(!setDnsServers(handle, null), "null DNS array rejected");
            check(!setDnsServers(handle, new String[]{next, null}), "null DNS element rejected");
            check(!setDnsServers(handle, new String[]{"bad", "0.0.0.0:53", "10.120.38.2:53", "192.0.2.53:54", next}),
                    "no valid DNS endpoint within the first four entries");
            check(setDnsServers(handle, new String[]{next}), "valid DNS update");
            check(Files.isSymbolicLink(Path.of("/proc/self/fd/5")), "DNS update kept the descriptor open");
        } finally {
            stop(handle);
        }
        check(!setDnsServers(handle, new String[]{initial}), "stopped tunnel rejects DNS updates");
    }

    private void checkConcurrentClose(long handle, Callbacks callbacks) throws Exception {
        callbacks.entered = new CountDownLatch(1);
        callbacks.release = new CountDownLatch(1);
        var ongoing = new FutureTask<>(() -> run(handle, "app", "list", "--json"));
        var caller = new Thread(ongoing);
        caller.setDaemon(true);
        caller.start();
        try {
            check(callbacks.entered.await(5, TimeUnit.SECONDS), "command entered the callback");
            close(handle);
            check(command(handle, new String[]{"status"}, null).exit() == 1, "closed handle rejects new calls");
        } finally {
            callbacks.release.countDown();
        }
        check(ongoing.get(5, TimeUnit.SECONDS).contains("ca_not_installed"), "in-flight command completed");
    }

    // The shell gives each case a separate open regular file. The native
    // start call owns it even when it cannot reach or start the session.
    private void rejectDescriptor(long handle, int descriptor, String[] resolvers) {
        Path entry = Path.of("/proc/self/fd/" + descriptor);
        check(Files.isSymbolicLink(entry), "test descriptor is open");
        check(start(handle, descriptor, false, resolvers) == 1, "failed startup status");
        check(!Files.isSymbolicLink(entry), "failed startup closed the descriptor");
    }

    private String run(long handle, String... args) {
        Result result = command(handle, args, null);
        check(result.exit() == 0, "command exit for " + String.join(" ", args));
        return new String(result.stdout(), StandardCharsets.UTF_8);
    }

    static void check(boolean condition, String description) {
        if (!condition) throw new AssertionError(description);
    }
}

record Result(int exit, byte[] stdout, byte[] stderr) {}

class Sink {
    int calls;
    int exit;
    public void line(String text) { throw new AssertionError("unexpected line"); }
    public void end(int code) {
        calls++;
        exit = code;
    }
}

class Callbacks {
    int uidCalls;
    int caCalls;
    int inventoryCalls;
    boolean lastUserAppsOnly;
    CountDownLatch entered;
    CountDownLatch release;

    public int uidOf(String name) {
        uidCalls++;
        throw new IllegalStateException("test UID failure");
    }

    public boolean userCaInstalled() {
        caCalls++;
        if (entered != null) {
            entered.countDown();
            try {
                Engine.check(release.await(5, TimeUnit.SECONDS), "the callback was released");
            } catch (InterruptedException e) {
                throw new AssertionError(e);
            }
        }
        throw new IllegalStateException("test CA failure");
    }

    public String personalAppIdentities(String excluded, boolean userAppsOnly) {
        inventoryCalls++;
        lastUserAppsOnly = userAppsOnly;
        throw new IllegalStateException("test inventory failure");
    }
}
JAVA

javac -d "$fixture/classes" "$fixture/Engine.java"
status=0
java -Xcheck:jni --enable-native-access=ALL-UNNAMED -cp "$fixture/classes" \
    li.mercury.adblocker.core.engine.Engine "$library" abd/testdata/isrg-root-x1.pem "$fixture" \
    5<>"$fixture/tunnel" 6<"$fixture/descriptor" 7<"$fixture/descriptor" 8<"$fixture/descriptor" 9<"$fixture/descriptor" \
    >"$fixture/jvm.log" 2>&1 || status=$?
cat "$fixture/jvm.log"
test "$status" -eq 0
if grep -q 'JNI local refs: .* exceeds capacity' "$fixture/jvm.log"; then
    exit 1
fi
