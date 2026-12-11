# Keep UniFFI / JNA native bindings and generated structs intact under R8
-keep class uniffi.rocx_android.** { *; }
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.Structure {
    public *;
}
-dontwarn java.awt.*
-dontwarn com.sun.jna.**
