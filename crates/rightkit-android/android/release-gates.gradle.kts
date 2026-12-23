// Release gates of an Android password provider. The app sets two extra properties (files), then applies this script:
//   extra["rightkit.gates.manifest"] = file("src/main/AndroidManifest.xml")
//   extra["rightkit.gates.allowlist"] = file("src/main/assets/<allowlist>.json")
//   apply(from = project(":rightkit-android").projectDir.resolve("release-gates.gradle.kts"))

import groovy.json.JsonSlurper

val gateManifest = extensions.extraProperties["rightkit.gates.manifest"] as File
val gateAllowlist = extensions.extraProperties["rightkit.gates.allowlist"] as File

// The manifest declares no accessibility service: filling never goes through accessibility.
val verifyNoAccessibilityService = tasks.register("verifyNoAccessibilityService") {
    doLast {
        // Comments declare nothing.
        val text = gateManifest.readText().replace(Regex("<!--.*?-->", RegexOption.DOT_MATCHES_ALL), "")
        check(!text.contains("BIND_ACCESSIBILITY_SERVICE") && !text.contains("android.accessibilityservice")) {
            "The manifest declares an accessibility service; filling must not go through accessibility."
        }
    }
}

// A release must not ship a placeholder allowlist: with no privileged browser listed, every browser is an ordinary app.
val verifyPrivilegedAllowlist = tasks.register("verifyPrivilegedAllowlist") {
    doLast {
        val parsed = JsonSlurper().parseText(gateAllowlist.readText()) as? Map<*, *>
        val apps = parsed?.get("apps") as? List<*>
        check(apps != null && apps.isNotEmpty()) {
            "${gateAllowlist.name} is still the placeholder (no apps). Fetch the published allowlist before a release build."
        }
    }
}

tasks.configureEach {
    if (name == "preBuild") dependsOn(verifyNoAccessibilityService)
    if (name == "preReleaseBuild") dependsOn(verifyPrivilegedAllowlist)
}
