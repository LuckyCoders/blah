import java.util.Properties

plugins {
    id("com.android.application") version "9.5.3"
}

android {
    namespace = "io.github.kopenkinda.blah"
    compileSdk = 37
    ndkVersion = "30.0.16248370"
    defaultConfig {
        applicationId = "io.github.kopenkinda.blah"
        // Android 12, for the system's wallpaper colors.
        minSdk = 31
        targetSdk = 37
        versionCode = 2
        versionName = "2.3.0"
        ndk { abiFilters += "arm64-v8a" }
    }
    signingConfigs {
        val keystorePath = System.getenv("BLAH_KEYSTORE")
        if (!keystorePath.isNullOrBlank()) {
            create("release") {
                storeFile = file(keystorePath)
                storePassword = System.getenv("BLAH_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("BLAH_KEY_ALIAS")
                keyPassword = System.getenv("BLAH_KEY_PASSWORD")
            }
        }
    }
    buildTypes {
        release {
            // Keep JNI entry points intact and sign with a release keystore when provided,
            // falling back to the debug key so release APKs remain directly installable.
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }
}

// Builds the Rust half with the NDK and puts it where the APK picks it up. Set `cargo` in
// local.properties when the cargo on PATH cannot build for Android, such as Homebrew's.
val rust = tasks.register<Exec>("rust") {
    val local = Properties().apply { file("local.properties").takeIf { it.exists() }?.reader()?.use(::load) }
    val cargo = local.getProperty("cargo") ?: "cargo"
    val os = System.getProperty("os.name").lowercase()
    val host = if ("mac" in os) "darwin-x86_64" else if ("windows" in os) "windows-x86_64" else "linux-x86_64"
    val tools = androidComponents.sdkComponents.ndkDirectory.get().dir("toolchains/llvm/prebuilt/$host/bin").asFile
    val clang = "$tools/aarch64-linux-android${android.defaultConfig.minSdk}-clang"
    workingDir("rust")
    environment("PATH", File(cargo).parent?.let { it + File.pathSeparator } .orEmpty() + System.getenv("PATH"))
    environment("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", clang)
    environment("CC_aarch64_linux_android", clang)
    environment("AR_aarch64_linux_android", "$tools/llvm-ar")
    commandLine(cargo, "build", "--release", "--target", "aarch64-linux-android")
    val built = file("rust/target/aarch64-linux-android/release/libblah.so")
    val packed = file("src/main/jniLibs/arm64-v8a/libblah.so")
    doLast { built.copyTo(packed, overwrite = true) }
}

tasks.named("preBuild") { dependsOn(rust) }
