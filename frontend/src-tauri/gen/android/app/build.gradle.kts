import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

// 发布签名。证书与口令只从 `gen/android/keystore.properties` 读，该文件已被
// `.gitignore` 排除；仓库里任何位置都不出现密钥。本机出包时由
// `scripts/build-android.sh --release` 从 `~/.diorama-signing/` 生成这个文件，
// CI 从仓库 secret 生成同一个文件 —— 两条路读的是同一份契约。
//
// 文件缺失时不注册签名配置：release 仍能构建，产出 `app-release-unsigned.apk`。
// 不在这里抛异常，是为了让「还没配密钥」表现为「包没签名」而不是「构建莫名失败」；
// 真正的闸门在出包脚本里（发布包没有签名就停下）。
val keystoreProperties = Properties().apply {
    val propFile = rootProject.file("keystore.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

val releaseStoreFile = keystoreProperties.getProperty("storeFile")?.let { file(it) }
val releaseStorePassword = keystoreProperties.getProperty("storePassword")
val releaseKeyAlias = keystoreProperties.getProperty("keyAlias")
val releaseKeyPassword = keystoreProperties.getProperty("keyPassword")
val hasReleaseSigning = releaseStoreFile?.exists() == true &&
    !releaseStorePassword.isNullOrBlank() &&
    !releaseKeyAlias.isNullOrBlank()

android {
    // `tauri android init` 的模板写的是 37，但公开的 SDK 仓库里目前最高只有
    // `platforms;android-36`（37 只有 37.0 这种带小版本的包，目录名不是
    // `android-37`，AGP 按 `compileSdk = 37` 找不到它）。所以这里跟到 36 ——
    // 与已安装的 platform-36 + build-tools 36.0.0 对齐。
    // 将来 SDK 仓库放出 37 之后，把这两行连同 SDK 目录一起升上去即可。
    compileSdk = 36
    namespace = "com.diorama.app"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "com.diorama.app"
        minSdk = 24
        targetSdk = 36
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = releaseStoreFile
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            // 没有 `keystore.properties` 时这里是 null，AGP 产出未签名包。
            signingConfig = signingConfigs.findByName("release")
            optimization {
               enable = true
            }
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildFeatures {
        buildConfig = true
    }
    packaging {
        jniLibs {
            // 语义召回的 libonnxruntime.so 由 Rust 侧（ort 的 load-dynamic）按路径
            // dlopen，所以安装时必须解压成磁盘上的真实文件（nativeLibraryDir），
            // 不能留在 APK 里按页对齐直接映射。
            useLegacyPackaging = true
            // AAR 里的 Java 绑定库用不到，只要运行时本体。
            excludes += "**/libonnxruntime4j_jni.so"
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    // 语义召回（bge-small-zh）的 ONNX Runtime。版本与桌面端下载的 1.21.0 一致；
    // ort 2.0.0-rc.13 只要求 API 17 以上。按 ABI 分包时每个 APK 只带自己那一份。
    implementation("com.microsoft.onnxruntime:onnxruntime-android:1.21.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))
