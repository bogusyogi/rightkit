# The native library finds these classes and methods by name (JNI). Do not rename or strip them.
-keep class com.orthiclabs.rightkit.android.RightKitNative { *; }
-keep class com.orthiclabs.rightkit.android.RightKitKeystore { *; }
-keep class com.orthiclabs.rightkit.android.RightKitBridgeException { *; }
# The vault exports are found by the class and method names (export_vault_jni!).
-keep class com.orthiclabs.rightkit.android.vault.NativeVault { *; }
# UniFFI's generated Kotlin reaches the library through JNA.
-keep class com.sun.jna.** { *; }
-keep class uniffi.** { *; }
-keep class com.orthiclabs.rightkit.android.core.** { *; }
# The models feature uses Android's certificate verifier through JNI.
-keep,includedescriptorclasses class org.rustls.platformverifier.** { *; }

# JNA ships desktop entry points that name java.awt, which Android has no part of. Nothing here calls them.
-dontwarn java.awt.**
