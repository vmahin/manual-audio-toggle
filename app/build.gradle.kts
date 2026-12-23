import java.io.FileInputStream
import java.util.Properties
import java.io.File

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "com.manualaudiotoggle"
    compileSdk = 36

    defaultConfig {
        applicationId = "com.manualaudiotoggle"
        minSdk = 24
        targetSdk = 36
        versionCode = 1
        versionName = "1.0.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    // Signing config - reads from env or keystore.properties
    signingConfigs {
        create("custom") {
            val storeFile = System.getenv("KEYSTORE_PATH")?.let { File(it) }
                ?: run {
                    val props = Properties()
                    val propFile = file("keystore.properties")
                    if (propFile.exists()) {
                        props.load(FileInputStream(propFile))
                        props["storeFile"]?.toString()?.let { File(it) }
                    } else null
                }
            val storePassword = System.getenv("KEYSTORE_PASSWORD")
                ?: run {
                    val props = Properties()
                    val propFile = file("keystore.properties")
                    if (propFile.exists()) {
                        props.load(FileInputStream(propFile))
                        props["storePassword"]?.toString()
                    } else null
                }
            val keyAlias = System.getenv("KEY_ALIAS")
                ?: run {
                    val props = Properties()
                    val propFile = file("keystore.properties")
                    if (propFile.exists()) {
                        props.load(FileInputStream(propFile))
                        props["keyAlias"]?.toString()
                    } else null
                }
            val keyPassword = System.getenv("KEY_PASSWORD")
                ?: run {
                    val props = Properties()
                    val propFile = file("keystore.properties")
                    if (propFile.exists()) {
                        props.load(FileInputStream(propFile))
                        props["keyPassword"]?.toString()
                    } else null
                }

            if (storeFile != null && storePassword != null && keyAlias != null && keyPassword != null) {
                this.storeFile = storeFile
                this.storePassword = storePassword
                this.keyAlias = keyAlias
                this.keyPassword = keyPassword
            } else if (project.hasProperty("ciBuild") || System.getenv("ciBuild") == "true") {
                throw GradleException("Signing credentials missing in CI - required for release build")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false  // Keep false initially to avoid R8 issues
            isShrinkResources = false
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.getByName("custom")
        }
        debug {
            // Also use custom keystore when present for consistent upgrades
            signingConfig = signingConfigs.getByName("custom")
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = true  // Critical: extracts libmat_core.so as executable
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
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.13.1")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.4")
    implementation("androidx.activity:activity-compose:1.9.0")
    implementation("androidx.compose.ui:ui:1.6.7")
    implementation("androidx.compose.ui:ui-graphics:1.6.7")
    implementation("androidx.compose.ui:ui-tooling-preview:1.6.7")
    implementation("androidx.compose.material3:material3:1.3.0")
implementation("androidx.compose.foundation:foundation-layout:1.7.0")
    implementation("com.github.topjohnwu.libsu:core:5.2.2")
    implementation("com.github.topjohnwu.libsu:service:5.2.2")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.1")
    androidTestImplementation("androidx.compose.ui:ui-test-junit4:1.6.7")
}