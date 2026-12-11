import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "dev.rocx"
    compileSdk = 36

    defaultConfig {
        minSdk = 33
        targetSdk = 35
        versionCode = 1
        versionName = "0.2.1"

        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    flavorDimensions += "edition"

    productFlavors {
        create("community") {
            dimension = "edition"
            applicationId = "dev.rocx.app"
            buildConfigField("Boolean", "IS_PRO", "false")
            buildConfigField("Boolean", "IS_AIRGAPPED", "false")
        }
        create("pro") {
            dimension = "edition"
            applicationId = "pro.rocx.app"
            buildConfigField("Boolean", "IS_PRO", "true")
            buildConfigField("Boolean", "IS_AIRGAPPED", "false")
        }
        create("proAirgapped") {
            dimension = "edition"
            applicationId = "pro.rocx.app.airgapped"
            buildConfigField("Boolean", "IS_PRO", "true")
            buildConfigField("Boolean", "IS_AIRGAPPED", "true")
        }
    }

    sourceSets {
        getByName("community") {
            jniLibs.srcDir("src/community/jniLibs")
            java.srcDir("src/community/kotlin")
        }
        getByName("pro") {
            java.srcDir("src/proShared/kotlin")
            res.srcDir("src/proShared/res")
            jniLibs.srcDir("src/proShared/jniLibs")
            manifest.srcFile("src/proShared/AndroidManifest.xml")
        }
        getByName("proAirgapped") {
            java.srcDir("src/proShared/kotlin")
            res.srcDir("src/proShared/res")
            jniLibs.srcDir("src/proShared/jniLibs")
            manifest.srcFile("src/proShared/AndroidManifest.xml")
        }
        getByName("testPro") {
            java.srcDir("src/testProShared/kotlin")
        }
        getByName("testProAirgapped") {
            java.srcDir("src/testProShared/kotlin")
        }
    }

    fun releaseConfigValue(name: String): String =
        providers.gradleProperty(name).orNull?.takeIf { it.isNotBlank() }
            ?: providers.environmentVariable(name).orNull?.takeIf { it.isNotBlank() }
            ?: ""

    val releaseKeystorePath = releaseConfigValue("ROCX_KEYSTORE_PATH")
    val releaseKeystorePassword = releaseConfigValue("ROCX_KEYSTORE_PASSWORD")
    val releaseKeyAlias = releaseConfigValue("ROCX_KEYSTORE_ALIAS")
    val releaseKeyPassword = releaseConfigValue("ROCX_KEY_PASSWORD")
    val hasReleaseSigning = releaseKeystorePath.isNotBlank() &&
        releaseKeystorePassword.isNotBlank() &&
        releaseKeyAlias.isNotBlank() &&
        releaseKeyPassword.isNotBlank()

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseKeystorePath)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
            isMinifyEnabled = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
        debug {
            isMinifyEnabled = false
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
        aidl = true
        buildConfig = true
    }
}

dependencies {
    implementation("net.java.dev.jna:jna:5.19.1@aar")

    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material3.window.size)
    implementation(libs.androidx.compose.material.icons.extended)
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.tooling.preview)
    debugImplementation(libs.androidx.compose.ui.tooling)

    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.work.runtime.ktx)
    implementation(libs.androidx.customview)
    implementation(libs.kotlinx.coroutines.android)

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)

    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(platform(libs.androidx.compose.bom))
    androidTestImplementation(libs.androidx.compose.ui.test.junit4)
    debugImplementation(libs.androidx.compose.ui.test.manifest)
}

val buildRust = providers.gradleProperty("buildRust").map { it.toBoolean() }.getOrElse(false)
val workspaceRoot = rootProject.layout.projectDirectory.dir("../..").asFile
val communityJniLibsDir = layout.projectDirectory.dir("src/community/jniLibs").asFile
val proJniLibsDir = layout.projectDirectory.dir("src/proShared/jniLibs").asFile
val kotlinMainDir = layout.projectDirectory.dir("src/main/kotlin").asFile

interface InjectedExecOps {
    @get:Inject
    val execOps: ExecOperations
}

fun registerRustBuildTask(name: String, proEdition: Boolean, targetJniLibsDir: File) =
    tasks.register(name) {
        group = "build"
        description = "Builds Rust Android FFI libraries via cargo-ndk and regenerates UniFFI Kotlin bindings."
        onlyIf { buildRust }

        val execOps = project.objects.newInstance<InjectedExecOps>().execOps

        doLast {
            val cargoArgs = mutableListOf(
                "cargo",
                "ndk",
                "-t", "arm64-v8a",
                "-t", "x86_64",
                "-p", "33",
                "-o", targetJniLibsDir.absolutePath,
                "build",
                "--manifest-path", File(workspaceRoot, "Cargo.toml").absolutePath,
                "-p", "rocx-android-ffi",
                "--release"
            )
            if (proEdition) {
                cargoArgs += listOf("--features", "pro")
            }

            execOps.exec {
                workingDir = workspaceRoot
                commandLine = cargoArgs
            }

            execOps.exec {
                workingDir = workspaceRoot
                commandLine = listOf(
                    "cargo",
                    "run",
                    "--manifest-path", File(workspaceRoot, "Cargo.toml").absolutePath,
                    "-p", "rocx-android-ffi",
                    "--features", "bindgen-cli",
                    "--bin", "uniffi-bindgen",
                    "--",
                    "generate",
                    "--library", File(targetJniLibsDir, "arm64-v8a/librocx_android.so").absolutePath,
                    "--language", "kotlin",
                    "--out-dir", kotlinMainDir.absolutePath
                )
            }
        }
    }

val buildRustCommunityTask = registerRustBuildTask(
    name = "buildRustAndroidLibsCommunity",
    proEdition = false,
    targetJniLibsDir = communityJniLibsDir,
)
val buildRustProTask = registerRustBuildTask(
    name = "buildRustAndroidLibsPro",
    proEdition = true,
    targetJniLibsDir = proJniLibsDir,
)

val requestedProFlavor = providers.gradleProperty("rustEdition")
    .map { it.equals("pro", ignoreCase = true) || it.equals("proAirgapped", ignoreCase = true) }
    .getOrElse(false) ||
    gradle.startParameter.taskNames.any { it.contains("Pro", ignoreCase = true) }

val buildRustAndroidLibs by tasks.registering {
    group = "build"
    description = "Opt-in Rust cargo-ndk + uniffi-bindgen task (-PbuildRust=true)."
    onlyIf { buildRust }
    dependsOn(if (requestedProFlavor) buildRustProTask else buildRustCommunityTask)
}

if (buildRust) {
    tasks.configureEach {
        when (name) {
            "preCommunityDebugBuild", "preCommunityReleaseBuild" -> dependsOn(buildRustCommunityTask)
            "preProDebugBuild", "preProReleaseBuild",
            "preProAirgappedDebugBuild", "preProAirgappedReleaseBuild" -> dependsOn(buildRustProTask)
        }
    }
}
