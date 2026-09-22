# JNI entry points. The native library resolves these classes and methods by their fully qualified
# names, so a host application that minifies its release build must not rename or remove them. WallHub
# for Android builds release with minification enabled, and without these rules the binding class can be
# obfuscated and every native call fails with an unresolved symbol.
-keep class io.steamcontent.sdk.NativeBindings { *; }
-keepclasseswithmembernames class io.steamcontent.sdk.** {
    native <methods>;
}
