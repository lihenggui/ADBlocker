# The Xposed API is compileOnly and provided by the framework at run time.
# The application module also declares compileOnly(libs.libxposed.api) so R8
# sees XposedModule and XposedInterface.Hooker on its library classpath and
# preserves their overridden callbacks automatically.
-dontwarn io.github.libxposed.annotation.**
-adaptresourcefilecontents META-INF/xposed/java_init.list
-keep,allowoptimization,allowobfuscation public class * extends io.github.libxposed.api.XposedModule {
    public <init>();
}
