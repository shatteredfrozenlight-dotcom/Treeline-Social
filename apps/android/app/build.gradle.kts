plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "social.treeline.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "social.treeline.app"
        minSdk = 26
        targetSdk = 35
        versionCode = 42
        versionName = "0.27.0"
        ndk {
            // The Rust engine is built for these (see scripts/build-android-rust.sh).
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Signed with the debug key so it installs straight away. Use your
            // own key before sharing it widely (see README).
            signingConfig = signingConfigs.getByName("debug")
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
    }
    packaging {
        jniLibs.useLegacyPackaging = false
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.core:core-ktx:1.15.0")
    // The app lock asks for the phone's own screen lock (fingerprint, face, PIN…).
    implementation("androidx.biometric:biometric:1.1.0")
    implementation("androidx.fragment:fragment-ktx:1.8.5")
    implementation("androidx.appcompat:appcompat:1.7.0") // the fingerprint dialog on Android 8 needs its theme
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    // UniFFI's generated Kotlin talks to the Rust engine through JNA.
    implementation("net.java.dev.jna:jna:5.15.0@aar")
    // QR scanning for pairing in person (camera only, nothing leaves the phone).
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    // Plays videos from posts (files already checked by Shield on the phone).
    implementation("androidx.media3:media3-exoplayer:1.5.1")
    implementation("androidx.media3:media3-ui:1.5.1")
}
