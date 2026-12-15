# The engine's native code finds Engine and Result by class name, and calls
# these callback methods by name on the instances passed across JNI
# (docs/engine-jni.md).
-keep class li.mercury.adblocker.core.engine.Engine { native <methods>; }
-keep class li.mercury.adblocker.core.engine.Result { public <init>(...); }
-keepclassmembers class * implements li.mercury.adblocker.core.engine.Callbacks {
    public <methods>;
}
-keepclassmembers class * implements li.mercury.adblocker.core.engine.LineSink {
    public <methods>;
}
