// Standalone build of the module (for development of the module itself). An app includes the module
// from its own settings instead:
//   include(":rightkit-agent-client")
//   project(":rightkit-agent-client").projectDir = file("<path to rightkit>/crates/rightkit-android/android-agent-client")
// In that case the app's plugin versions apply and this file is not read.

pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
    plugins {
        id("com.android.library") version "8.7.3"
        id("org.jetbrains.kotlin.android") version "2.0.21"
    }
}

dependencyResolutionManagement {
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "rightkit-agent-client"
