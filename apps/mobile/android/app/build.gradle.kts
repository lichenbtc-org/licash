import java.time.Instant
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.compose)
}

fun git(vararg args: String): String = runCatching {
    providers.exec {
        commandLine("git", *args)
        isIgnoreExitValue = true
    }.standardOutput.asText.get().trim()
}.getOrDefault("")

// The commit built, shown beside the version: "unknown" outside a git checkout.
val commit: String = git("rev-parse", "--short", "HEAD").ifEmpty { "unknown" }

// The version, from the commit's time (docs/releases.md): its code the
// minutes since 1970, so each build of main installs over the one before
// and over every beta (beta-1's code was 2), its name the commit's day in
// UTC. A shallow checkout knows its commit's time. Outside a git checkout,
// code 1 and "unknown": such an APK installs over nothing published.
val commitSeconds: Long? = git("log", "-1", "--format=%ct").toLongOrNull()
val code: Int = commitSeconds?.let { Math.toIntExact(it / 60) } ?: 1
val day: String = commitSeconds?.let {
    DateTimeFormatter.ofPattern("yyyy.MM.dd").withZone(ZoneOffset.UTC).format(Instant.ofEpochSecond(it))
} ?: "unknown"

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
        versionCode = code
        versionName = day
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
