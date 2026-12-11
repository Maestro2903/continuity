plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
    id("com.google.protobuf")
}

val generatedJniLibs = layout.buildDirectory.dir("generated/jniLibs")
val buildContinuityQuic by tasks.registering(Exec::class) {
    workingDir(project.file("../../linux"))
    outputs.dir(generatedJniLibs)
    // Cargo tracks the native workspace's inputs.
    outputs.upToDateWhen { false }
    commandLine(
        "cargo", "ndk", "-t", "arm64-v8a", "-t", "x86_64", "-p", "34",
        "-o", generatedJniLibs.get().asFile.absolutePath,
        "build", "--release", "--locked", "-p", "continuity-quic-android"
    )
}

tasks.matching { it.name == "preBuild" }.configureEach {
    dependsOn(buildContinuityQuic)
}

android {
    namespace = "com.continuity.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.continuity.app"
        minSdk = 34
        targetSdk = 34
        versionCode = 1
        versionName = "0.1.0"
    }

    buildFeatures {
        aidl = true
        compose = true
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("main") {
            jniLibs.setSrcDirs(listOf(generatedJniLibs))
            (this as org.gradle.api.plugins.ExtensionAware)
                .extensions
                .configure<org.gradle.api.file.SourceDirectorySet>("proto") {
                    srcDir("../../proto")
                }
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

protobuf {
    protoc {
        artifact = "com.google.protobuf:protoc:4.28.2"
    }
    generateProtoTasks {
        all().forEach { task ->
            task.builtins {
                create("java") {
                    option("lite")
                }
            }
        }
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("androidx.activity:activity-compose:1.10.0")
    implementation(platform("androidx.compose:compose-bom:2025.05.00"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3:1.4.0-alpha14")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.camera:camera-camera2:1.4.2")
    implementation("androidx.camera:camera-lifecycle:1.4.2")
    implementation("androidx.camera:camera-view:1.4.2")
    implementation("com.google.zxing:core:3.5.3")
    implementation("com.google.protobuf:protobuf-javalite:4.28.2")
    implementation("dev.rikka.shizuku:api:13.1.5")
    implementation("dev.rikka.shizuku:provider:13.1.5")
}
