plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// Android only installs an update that is signed with the same key as the app before it.
val keystore: String? = System.getenv("PONY_KEYSTORE")

android {
    namespace = "dev.pony.app"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.pony.app"
        minSdk = 26
        targetSdk = 36
        // Grows by itself, so that each build is an update of the ones before.
        versionCode = (System.currentTimeMillis() / 60_000 - 29_000_000).toInt()
        // The number of commits, from build.mjs.
        versionName = System.getenv("PONY_VERSION") ?: "0.1.0"
    }
    signingConfigs {
        if (keystore != null) {
            create("release") {
                storeFile = file(keystore)
                storePassword = System.getenv("PONY_KEYSTORE_PASSWORD")
                keyAlias = "pony"
                keyPassword = System.getenv("PONY_KEYSTORE_PASSWORD")
            }
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.getByName(if (keystore != null) "release" else "debug")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    // The interface has fonts and scripts that are small already.
    androidResources { noCompress += listOf("woff2") }
}

kotlin { compilerOptions { jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17 } }

dependencies {
    implementation("androidx.activity:activity-ktx:1.11.0")
    implementation("androidx.core:core-ktx:1.17.0")
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
}
