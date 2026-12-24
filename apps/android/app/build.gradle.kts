plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
    id("org.jetbrains.kotlin.plugin.serialization")
}
val deviceLab = providers.gradleProperty("memoweaveDeviceLab").map(String::toBooleanStrict).getOrElse(false)
val slimAbi = providers.gradleProperty("memoweaveSlimAbi").map(String::toBooleanStrict).getOrElse(false)
if (deviceLab) {
    layout.buildDirectory.set(rootProject.layout.buildDirectory.dir("device-lab-app"))
}
val syncAssetDirectory=layout.buildDirectory.dir("generated/production-sync-assets")
val syncKotlinDirectory=layout.buildDirectory.dir("generated/production-sync-kotlin")
val calendarTestAssets=layout.buildDirectory.dir("generated/calendar-test-assets")
val stageSyncSchema by tasks.registering(Copy::class) {from("../../../specs/sync/messages.schema.json");into(syncAssetDirectory.map {it.dir("sync")})}
val stageSyncKotlin by tasks.registering(Sync::class) {
    from("../../../specs/sync/kotlin") { exclude("SchemaValidator.kt", "WireCodec.kt") }
    into(syncKotlinDirectory)
}
val stageCalendarTruth by tasks.registering(Copy::class) {
    from("../../../evals/fixtures/calendar/navigation.json") { into("calendar") }
    into(calendarTestAssets)
}
tasks.named("preBuild").configure {dependsOn(stageSyncSchema, stageSyncKotlin)}
tasks.withType<org.gradle.api.tasks.testing.Test>().configureEach {systemProperty("memoweave.workspaceRoot",rootProject.projectDir.parentFile.parentFile.absolutePath)}
android {
    namespace="memoweave"
    compileSdk=35
    buildToolsVersion="35.0.0"
    defaultConfig {
        applicationId = "org.memoweave.app"
        minSdk = 31
        targetSdk = 35
        versionCode = 31
        versionName = "0.1.31"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        manifestPlaceholders["applicationLabel"] = "织记"
    }
    val releaseStorePath = (
        System.getenv("MEMOWEAVE_ANDROID_KEYSTORE_FILE")
            ?: System.getenv("MEMOWEAVE_RELEASE_STORE_FILE")
        )?.takeIf { it.isNotBlank() }
    val releaseStorePass = (
        System.getenv("MEMOWEAVE_ANDROID_KEYSTORE_PASSWORD")
            ?: System.getenv("MEMOWEAVE_RELEASE_STORE_PASSWORD")
        )?.takeIf { it.isNotBlank() }
    val releaseKeyAlias = (
        System.getenv("MEMOWEAVE_ANDROID_KEY_ALIAS")
            ?: System.getenv("MEMOWEAVE_RELEASE_KEY_ALIAS")
        )?.takeIf { it.isNotBlank() }
    val releaseKeyPass = (
        System.getenv("MEMOWEAVE_ANDROID_KEY_PASSWORD")
            ?: System.getenv("MEMOWEAVE_RELEASE_KEY_PASSWORD")
        )?.takeIf { it.isNotBlank() }
    val hasReleaseSigning = releaseStorePath != null &&
        releaseStorePass != null &&
        releaseKeyAlias != null &&
        releaseKeyPass != null &&
        file(releaseStorePath).isFile
    if (hasReleaseSigning) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseStorePath!!)
                storePassword = releaseStorePass
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPass
            }
        }
    }
    buildTypes {
        getByName("release") {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }
    if (slimAbi) {
        splits {
            abi {
                isEnable = true
                reset()
                include("arm64-v8a")
                isUniversalApk = false
            }
        }
    }
    if (deviceLab) {
        buildTypes.getByName("debug") {
            applicationIdSuffix = ".devicelab"
            manifestPlaceholders["applicationLabel"] = "织记设备验证"
        }
    }
    buildFeatures { compose=true; buildConfig=true }
    compileOptions { sourceCompatibility=JavaVersion.VERSION_17; targetCompatibility=JavaVersion.VERSION_17 }
    kotlinOptions { jvmTarget="17" }
    sourceSets.getByName("main") {
        java.srcDirs("../../../specs/common/generated", "../../../specs/speech/kotlin", syncKotlinDirectory)
    }
    sourceSets.getByName("main").assets.srcDir(syncAssetDirectory)
    sourceSets.getByName("androidTest").assets.srcDir(stageCalendarTruth)
    packaging { resources.excludes += "/META-INF/{AL2.0,LGPL2.1}" }
}
dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.01.01"))
    implementation("androidx.activity:activity-compose:1.10.0")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.7.3")
    implementation("com.microsoft.onnxruntime:onnxruntime-android:1.24.3")
    implementation("androidx.work:work-runtime-ktx:2.10.0")
    implementation("androidx.camera:camera-core:1.4.1")
    implementation("androidx.camera:camera-camera2:1.4.1")
    implementation("androidx.camera:camera-lifecycle:1.4.1")
    implementation("androidx.camera:camera-view:1.4.1") {
        exclude(group = "androidx.appcompat", module = "appcompat")
    }
    implementation("com.google.zxing:core:3.5.3")
    debugImplementation("androidx.compose.ui:ui-tooling")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test.uiautomator:uiautomator:2.3.0")
}
