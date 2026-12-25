# MemoWeave Android Companion R8 / ProGuard Rules

# Preserve annotations, generics, inner classes, and line numbers for diagnostics & serialization
-keepattributes *Annotation*, Signature, InnerClasses, EnclosingMethod, SourceFile, LineNumberTable

# kotlinx.serialization core + generated serializers
-keepattributes RuntimeVisibleAnnotations, AnnotationDefault
-dontwarn kotlinx.serialization.**
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class memoweave.**$$serializer { *; }
-keepclassmembers class memoweave.** {
    *** Companion;
}
-keepclasseswithmembers class memoweave.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep @kotlinx.serialization.Serializable class * { *; }

# Preserve MemoWeave wire, contract, capture, sync, cache, security, chat, and quick-capture serialization models
-keep class memoweave.syncwire.** { *; }
-keep class memoweave.contracts.** { *; }
-keep class memoweave.capture.** { *; }
-keep class memoweave.sync.** { *; }
-keep class memoweave.cache.** { *; }
-keep class memoweave.security.** { *; }
-keep class memoweave.ui.chat.** { *; }
-keep class memoweave.ui.timeline.QuickCaptureDraft { *; }
-keep class memoweave.ui.timeline.QuickCaptureDraft$** { *; }

# Preserve ONNX Runtime Android JNI classes & native method callbacks
-keep class ai.onnxruntime.** { *; }
-dontwarn ai.onnxruntime.**

# Preserve WorkManager ListenableWorker subclasses & constructors
-keep class * extends androidx.work.ListenableWorker {
    public <init>(android.content.Context, androidx.work.WorkerParameters);
}
-keep class memoweave.sync.SyncWorker { *; }
-keep class memoweave.sync.BackgroundSyncWorker { *; }

# Preserve Android entry points (Activity / Service / TileService / AppWidgetProvider)
-keep public class memoweave.MainActivity { *; }
-keep public class memoweave.capture.CaptureService { *; }
-keep public class memoweave.capture.RecordingTileService { *; }
-keep public class memoweave.ui.QuickRecordWidgetProvider { *; }

# Preserve CameraX Camera2 config provider & offline ZXing QR decoder
-keep class androidx.camera.camera2.Camera2Config$DefaultProvider { *; }
-keep class androidx.camera.core.impl.Quirk { *; }
-keep class * implements androidx.camera.core.impl.Quirk { *; }
-keep class com.google.zxing.qrcode.** { *; }
-dontwarn com.google.common.util.concurrent.**
-dontwarn com.google.errorprone.annotations.**
-dontwarn javax.annotation.**

# Suppress benign JVM/Kotlin warnings from transitive libraries
-dontwarn java.lang.invoke.**
-dontwarn org.codehaus.mojo.animal_sniffer.**
