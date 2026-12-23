// Agent daemon client, transcript reducer, session loading, offline cache, pairing store,
// on-device runtime handle and library load, and Compose-free screen state holders for Android hosts. Kotlin over the platform: no third-party runtime
// dependency and no native library of its own. The host supplies storage names and wording.

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.orthiclabs.rightkit.android.agent"
    compileSdk = 35

    defaultConfig {
        minSdk = 28
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    jvmToolchain(17)
}
