plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.compose)
}

// The commit built, shown beside the version: "unknown" outside a git checkout.
val commit: String = runCatching {
    providers.exec {
        commandLine("git", "rev-parse", "--short", "HEAD")
        isIgnoreExitValue = true
    }.standardOutput.asText.get().trim()
}.getOrDefault("").ifEmpty { "unknown" }

// A beta's version, from its tag beta-<n> (CI's LICASH_VERSION,
// docs/releases.md): "beta-<n>", its code n + 1, above main's 1, so a beta
// installs over the main build and the next beta over it (and the main
// build over no beta). Main's otherwise.
val betaTag: String? = System.getenv("LICASH_VERSION")?.takeIf { it.isNotEmpty() }
val beta: Int? = betaTag?.let {
    requireNotNull(Regex("beta-(\\d+)").matchEntire(it)) { "LICASH_VERSION $it: not beta-<n>" }
}?.groupValues?.get(1)?.toInt()

// What ../native.sh builds: the wallet core, its bindings and the chain.
val native = layout.buildDirectory.dir("native").get().asFile

android {
    namespace = "org.licash.wallet"
    compileSdk {
        version = release(37) {
            minorApiLevel = 1
        }
    }

    defaultConfig {
        applicationId = "org.licash.wallet"
        minSdk = 26
        targetSdk = 36
        versionCode = beta?.plus(1) ?: 1
        versionName = betaTag ?: "0.0.1"
        buildConfigField("String", "COMMIT", "\"$commit\"")
        // The ABIs ../native.sh builds the wallet core for.
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("main") {
            kotlin.directories += native.resolve("kotlin").path
            jniLibs.directories += native.resolve("jniLibs").path
        }
    }
}

val checkNative = tasks.register("checkNative") {
    val aar = native.resolve("chain.aar")
    doLast {
        check(aar.exists()) { "run ../native.sh first: no $aar" }
    }
}

tasks.named("preBuild") {
    dependsOn(checkNative)
}

dependencies {
    implementation(files(native.resolve("chain.aar")))
    implementation(libs.jna) {
        artifact {
            type = "aar"
        }
    }
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.preview)
    implementation(libs.icons)
    implementation(libs.activity.compose)
    implementation(libs.core)
    implementation(libs.lifecycle.compose)
    implementation(libs.lifecycle.viewmodel)
    implementation(libs.lifecycle.process)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)
    implementation(libs.coroutines)
    implementation(libs.zxing)
    debugImplementation(libs.compose.tooling)
    testImplementation(libs.junit)
}
