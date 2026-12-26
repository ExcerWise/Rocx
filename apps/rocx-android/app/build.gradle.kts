import java.io.ByteArrayOutputStream
import java.util.Properties
import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

val proNativeLibraries = providers.gradleProperty("rocxProJniDir").getOrElse("src/proShared/jniLibs")

android {
    namespace = "dev.rocx"
    compileSdk = 36

    defaultConfig {
        minSdk = 33
        targetSdk = 35
        versionCode = 5
        versionName = "0.4.0"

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
            jniLibs.srcDir(proNativeLibraries)
            manifest.srcFile("src/proShared/AndroidManifest.xml")
        }
        getByName("proAirgapped") {
            java.srcDir("src/proShared/kotlin")
            res.srcDir("src/proShared/res")
            jniLibs.srcDir(proNativeLibraries)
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

    val localProps = Properties().apply {
        val localPropertiesFile = rootProject.file("local.properties")
        if (localPropertiesFile.isFile) {
            localPropertiesFile.inputStream().use { load(it) }
        }
    }

    val releaseKeystorePath = releaseConfigValue("ROCX_KEYSTORE_PATH")
    val releaseKeystorePassword = releaseConfigValue("ROCX_KEYSTORE_PASSWORD")
    val releaseKeyAlias = releaseConfigValue("ROCX_KEYSTORE_ALIAS")
    val releaseKeyPassword = releaseConfigValue("ROCX_KEY_PASSWORD")
    val hasReleaseSigning = releaseKeystorePath.isNotBlank() &&
        releaseKeystorePassword.isNotBlank() &&
        releaseKeyAlias.isNotBlank() &&
        releaseKeyPassword.isNotBlank()
    val allowLocalReleaseSigning =
        providers.gradleProperty("localReleaseSigning").map { it.toBoolean() }.getOrElse(false) ||
            providers.environmentVariable("ROCX_LOCAL_RELEASE_SIGNING").map { it.toBoolean() }.getOrElse(false) ||
            localProps.getProperty("localReleaseSigning")?.toBoolean() == true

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
            signingConfig = when {
                hasReleaseSigning -> signingConfigs.getByName("release")
                allowLocalReleaseSigning -> signingConfigs.getByName("debug")
                else -> null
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


    buildFeatures {
        compose = true
        aidl = true
        buildConfig = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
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
val proJniLibsDir = file(proNativeLibraries)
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
            val manifest = if (proEdition) {
                File(workspaceRoot, "../../apps/rocx-pro-android/Cargo.toml").canonicalFile
            } else File(workspaceRoot, "Cargo.toml")
            check(manifest.isFile) { "Missing edition manifest: $manifest" }
            val cargoArgs = mutableListOf(
                "cargo",
                "ndk",
                "-t", "arm64-v8a",
                "-t", "x86_64",
                "--platform", "33",
                "-o", targetJniLibsDir.absolutePath,
                "build",
                "--manifest-path", manifest.absolutePath,
                "-p", if (proEdition) "rocx-pro-android" else "rocx-android-ffi",
                "--locked", "--release"
            )

            execOps.exec {
                workingDir = manifest.parentFile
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

tasks.register("buildRustAndroidLibs") {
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

val rocxFreeApplicationId = "dev.rocx.app"
val rocxFreeMainActivity = "dev.rocx.MainActivity"
val adbExecutable = androidComponents.sdkComponents.adb
val requestedAndroidDevice = providers.gradleProperty("androidDevice")
    .orElse(providers.environmentVariable("ANDROID_SERIAL"))
    .orElse("")
val launchAfterInstall = providers.gradleProperty("launchApp").map { it.toBoolean() }.getOrElse(true)
val releaseBuildIsSigned = android.buildTypes.getByName("release").signingConfig != null

fun registerRocxFreeDeployTask(
    name: String,
    variantLabel: String,
    assembleTaskName: String,
    installTaskName: String,
    apkRelativePath: String,
    requireSignedRelease: Boolean,
) = tasks.register(name) {
    group = "install"
    description = "Builds, installs, and launches Rocx Free ($variantLabel) on connected virtual or physical Android devices."

    val targetSerial = requestedAndroidDevice.get().trim()
    if (!requireSignedRelease || releaseBuildIsSigned) {
        dependsOn(if (targetSerial.isNotEmpty()) assembleTaskName else installTaskName)
    }

    val execOps = project.objects.newInstance<InjectedExecOps>().execOps
    val apkFile = layout.buildDirectory.file(apkRelativePath)

    doLast {
        if (requireSignedRelease && !releaseBuildIsSigned) {
            throw GradleException(
                "Rocx Free release build is unsigned. Pass -PlocalReleaseSigning=true (debug keystore for local devices) " +
                    "or set ROCX_KEYSTORE_PATH, ROCX_KEYSTORE_PASSWORD, ROCX_KEYSTORE_ALIAS, and ROCX_KEY_PASSWORD."
            )
        }

        val adb = adbExecutable.get().asFile.absolutePath
        val devicesOutput = ByteArrayOutputStream()
        execOps.exec {
            commandLine(adb, "devices")
            standardOutput = devicesOutput
        }
        val onlineDevices = devicesOutput.toString(Charsets.UTF_8.name())
            .lineSequence()
            .drop(1)
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .mapNotNull { line ->
                val parts = line.split(Regex("\\s+"))
                if (parts.size >= 2 && parts[1] == "device") parts[0] else null
            }
            .toList()

        val targets = if (targetSerial.isNotEmpty()) {
            if (targetSerial !in onlineDevices) {
                throw GradleException(
                    "Requested Android device '$targetSerial' is not online. Connected devices: " +
                        if (onlineDevices.isEmpty()) "(none)" else onlineDevices.joinToString(", ")
                )
            }
            listOf(targetSerial)
        } else {
            if (onlineDevices.isEmpty()) {
                throw GradleException(
                    "No online Android virtual or physical devices detected by adb. " +
                        "Start an emulator or connect a device with USB debugging enabled."
                )
            }
            onlineDevices
        }

        if (targetSerial.isNotEmpty()) {
            val apk = apkFile.get().asFile
            if (!apk.isFile) {
                throw GradleException("Expected built APK at ${apk.absolutePath}")
            }
            execOps.exec {
                commandLine(adb, "-s", targetSerial, "install", "-r", "-d", apk.absolutePath)
            }
        }

        if (launchAfterInstall) {
            for (serial in targets) {
                execOps.exec {
                    commandLine(adb, "-s", serial, "shell", "am", "start", "-n", "$rocxFreeApplicationId/$rocxFreeMainActivity")
                }
            }
        }
    }
}

registerRocxFreeDeployTask(
    name = "deployRocxFreeDebug",
    variantLabel = "communityDebug",
    assembleTaskName = "assembleCommunityDebug",
    installTaskName = "installCommunityDebug",
    apkRelativePath = "outputs/apk/community/debug/app-community-debug.apk",
    requireSignedRelease = false,
)

registerRocxFreeDeployTask(
    name = "deployRocxFreeRelease",
    variantLabel = "communityRelease",
    assembleTaskName = "assembleCommunityRelease",
    installTaskName = "installCommunityRelease",
    apkRelativePath = "outputs/apk/community/release/app-community-release.apk",
    requireSignedRelease = true,
)
