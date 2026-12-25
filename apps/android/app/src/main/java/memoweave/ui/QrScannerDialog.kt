package memoweave.ui

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import android.util.Size
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.FocusMeteringAction
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.GlobalHistogramBinarizer
import com.google.zxing.common.HybridBinarizer
import memoweave.sync.NativeSyncClient
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme
import memoweave.ui.theme.SyncDialogSystemBars
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Pure, offline ZXing QR luminance decoder handling arbitrary YUV_420_888 row strides.
 * Separated from CameraX ImageProxy so unit tests can validate real QR decoding deterministically.
 */
internal object QrFrameDecoder {
    fun createQrReader(): MultiFormatReader = MultiFormatReader().apply {
        setHints(
            mapOf(
                DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
                DecodeHintType.TRY_HARDER to true,
                DecodeHintType.CHARACTER_SET to "UTF-8",
            ),
        )
    }

    /**
     * Copies the Y luminance plane into a tightly-packed `width * height` array, cleanly stripping
     * any row-stride padding present on Snapdragon / MediaTek / Exynos camera buffers.
     */
    fun extractTightYPlane(
        buffer: ByteBuffer,
        width: Int,
        height: Int,
        rowStride: Int,
        pixelStride: Int = 1,
        reusableOut: ByteArray? = null,
    ): ByteArray {
        require(width > 0 && height > 0)
        val total = width * height
        val out = if (reusableOut != null && reusableOut.size == total) reusableOut else ByteArray(total)
        val duplicate = buffer.duplicate()
        duplicate.rewind()
        if (pixelStride == 1 && rowStride == width && duplicate.remaining() >= total) {
            duplicate.get(out, 0, total)
            return out
        }
        val rowBuf = ByteArray(maxOf(rowStride, width * pixelStride))
        for (y in 0 until height) {
            val remaining = duplicate.remaining()
            if (remaining <= 0) break
            val rowOffset = y * width
            if (pixelStride == 1) {
                val readLen = minOf(width, remaining)
                duplicate.get(out, rowOffset, readLen)
                val skip = minOf(maxOf(0, rowStride - readLen), duplicate.remaining())
                if (skip > 0) duplicate.position(duplicate.position() + skip)
            } else {
                val readLen = minOf(rowStride, remaining)
                duplicate.get(rowBuf, 0, readLen)
                for (x in 0 until width) {
                    val srcIdx = x * pixelStride
                    out[rowOffset + x] = if (srcIdx < readLen) rowBuf[srcIdx] else 0
                }
            }
        }
        return out
    }

    fun decodeQrFromLuminance(
        yBytes: ByteArray,
        width: Int,
        height: Int,
        reader: MultiFormatReader = createQrReader(),
    ): String? {
        if (width <= 0 || height <= 0 || yBytes.size < width * height) return null
        val source = PlanarYUVLuminanceSource(
            yBytes,
            width,
            height,
            0,
            0,
            width,
            height,
            false,
        )
        return try {
            try {
                reader.decodeWithState(BinaryBitmap(HybridBinarizer(source))).text
            } catch (_: NotFoundException) {
                reader.reset()
                try {
                    reader.decodeWithState(BinaryBitmap(GlobalHistogramBinarizer(source))).text
                } catch (_: NotFoundException) {
                    null
                }
            }
        } catch (_: Exception) {
            null
        } finally {
            reader.reset()
        }
    }

    fun isValidPairingQrPayload(raw: String): Boolean {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return false
        return NativeSyncClient.validatePairingCode(trimmed) == null ||
            NativeSyncClient.isSixDigitPairingCode(trimmed)
    }
}

private class QrImageAnalyzer(
    private val onResult: (String) -> Unit,
    private val onNonPairingQr: () -> Unit,
) : ImageAnalysis.Analyzer {
    private val reader = QrFrameDecoder.createQrReader()
    private val decodedOnce = AtomicBoolean(false)
    private var reusableY: ByteArray? = null
    private var lastHintMs = 0L

    override fun analyze(imageProxy: ImageProxy) {
        try {
            if (decodedOnce.get()) return
            val plane = imageProxy.planes.firstOrNull() ?: return
            val width = imageProxy.width
            val height = imageProxy.height
            if (width <= 0 || height <= 0) return
            val yBytes = QrFrameDecoder.extractTightYPlane(
                buffer = plane.buffer,
                width = width,
                height = height,
                rowStride = plane.rowStride,
                pixelStride = plane.pixelStride,
                reusableOut = reusableY,
            )
            reusableY = yBytes
            val decoded = QrFrameDecoder.decodeQrFromLuminance(yBytes, width, height, reader)
                ?.trim()
                ?.takeIf { it.isNotEmpty() }
                ?: return
            if (QrFrameDecoder.isValidPairingQrPayload(decoded)) {
                if (decodedOnce.compareAndSet(false, true)) {
                    onResult(decoded)
                }
            } else {
                val now = System.currentTimeMillis()
                if (now - lastHintMs >= 2000L) {
                    lastHintMs = now
                    onNonPairingQr()
                }
            }
        } catch (_: Exception) {
            // Keep scanning safely on transient frame errors.
        } finally {
            imageProxy.close()
        }
    }
}

/**
 * Full-screen, 100% offline CameraX + ZXing QR scanner dialog for one-shot Desktop pairing.
 * Requests `Manifest.permission.CAMERA` cleanly at runtime and falls back smoothly to 6-digit code entry if denied.
 */
@Composable
fun QrScannerDialog(
    onQrDecoded: (String) -> Unit,
    onUseShortCode: () -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val colors = MemoWeaveTheme.colors

    var hasCameraPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED,
        )
    }
    var permissionRequested by remember { mutableStateOf(false) }
    var cameraError by remember { mutableStateOf<String?>(null) }
    var invalidQrHint by remember { mutableStateOf(false) }
    var torchEnabled by remember { mutableStateOf(false) }
    var hasFlash by remember { mutableStateOf(false) }
    var boundCamera by remember { mutableStateOf<Camera?>(null) }

    val permissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        permissionRequested = true
        hasCameraPermission = granted
    }

    LaunchedEffect(Unit) {
        if (!hasCameraPermission && !permissionRequested) {
            permissionLauncher.launch(Manifest.permission.CAMERA)
        }
    }

    LaunchedEffect(invalidQrHint) {
        if (invalidQrHint) {
            kotlinx.coroutines.delay(2500L)
            invalidQrHint = false
        }
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        SyncDialogSystemBars(darkTheme = true)
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black),
        ) {
            if (hasCameraPermission && cameraError == null) {
                val analysisExecutor = remember {
                    Executors.newSingleThreadExecutor { r ->
                        Thread(r, "memoweave-qr-scan").apply { isDaemon = true }
                    }
                }
                val mainExecutor = remember(context) { ContextCompat.getMainExecutor(context) }
                var cameraProviderRef by remember { mutableStateOf<ProcessCameraProvider?>(null) }
                val previewView = remember {
                    PreviewView(context).apply {
                        implementationMode = PreviewView.ImplementationMode.COMPATIBLE
                        scaleType = PreviewView.ScaleType.FILL_CENTER
                    }
                }

                DisposableEffect(lifecycleOwner) {
                    val providerFuture = ProcessCameraProvider.getInstance(context)
                    providerFuture.addListener(
                        {
                            try {
                                val provider = providerFuture.get()
                                cameraProviderRef = provider
                                val resolutionSelector = ResolutionSelector.Builder()
                                    .setResolutionStrategy(
                                        ResolutionStrategy(
                                            Size(1280, 720),
                                            ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER,
                                        ),
                                    )
                                    .build()
                                val preview = Preview.Builder()
                                    .setResolutionSelector(resolutionSelector)
                                    .build()
                                    .also { it.surfaceProvider = previewView.surfaceProvider }
                                val analysis = ImageAnalysis.Builder()
                                    .setResolutionSelector(resolutionSelector)
                                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                                    .build()
                                    .also { useCase ->
                                        useCase.setAnalyzer(
                                            analysisExecutor,
                                            QrImageAnalyzer(
                                                onResult = { payload ->
                                                    mainExecutor.execute {
                                                        runCatching { provider.unbindAll() }
                                                        onQrDecoded(payload)
                                                    }
                                                },
                                                onNonPairingQr = {
                                                    mainExecutor.execute { invalidQrHint = true }
                                                },
                                            ),
                                        )
                                    }
                                provider.unbindAll()
                                val camera = provider.bindToLifecycle(
                                    lifecycleOwner,
                                    CameraSelector.DEFAULT_BACK_CAMERA,
                                    preview,
                                    analysis,
                                )
                                boundCamera = camera
                                hasFlash = camera.cameraInfo.hasFlashUnit()
                            } catch (err: Exception) {
                                cameraError = "无法启动相机，请改用 6 位同步码连接"
                            }
                        },
                        mainExecutor,
                    )
                    onDispose {
                        runCatching { boundCamera?.cameraControl?.enableTorch(false) }
                        runCatching { cameraProviderRef?.unbindAll() }
                        boundCamera = null
                        analysisExecutor.shutdownNow()
                    }
                }

                AndroidView(
                    factory = { previewView },
                    modifier = Modifier
                        .fillMaxSize()
                        .pointerInput(boundCamera) {
                            detectTapGestures { offset ->
                                val cam = boundCamera ?: return@detectTapGestures
                                runCatching {
                                    val point = previewView.meteringPointFactory.createPoint(offset.x, offset.y)
                                    val action = FocusMeteringAction.Builder(point)
                                        .setAutoCancelDuration(3, TimeUnit.SECONDS)
                                        .build()
                                    cam.cameraControl.startFocusAndMetering(action)
                                }
                            }
                        },
                )

                // Dark scrim with clear rounded viewfinder cutout & animated scan beam
                QrViewfinderOverlay(
                    accentColor = colors.brand,
                    modifier = Modifier.fillMaxSize(),
                )
            } else {
                // Permission denied or camera unavailable fallback
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(Color(0xFF0E1117))
                        .padding(horizontal = 24.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(20.dp),
                        color = colors.surface,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Column(
                            modifier = Modifier.padding(22.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Surface(
                                shape = CircleShape,
                                color = colors.brandSoft,
                                modifier = Modifier.size(52.dp),
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    Icon(
                                        MemoWeaveIcons.QrCode,
                                        contentDescription = null,
                                        tint = colors.brand,
                                        modifier = Modifier.size(26.dp),
                                    )
                                }
                            }
                            Text(
                                text = cameraError ?: "需要相机权限以扫描配对二维码",
                                style = MaterialTheme.typography.titleMedium.copy(
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.textPrimary,
                                ),
                                textAlign = TextAlign.Center,
                            )
                            Text(
                                text = "相机仅在本机离线识别电脑端「织记」配对二维码，不会拍照存档或上传。您也可以直接使用电脑端显示的 6 位同步码一键连接。",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.textSecondary,
                                textAlign = TextAlign.Center,
                            )
                            Spacer(Modifier.height(4.dp))
                            Button(
                                onClick = onUseShortCode,
                                modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp),
                                shape = RoundedCornerShape(12.dp),
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = colors.brand,
                                    contentColor = colors.onBrand,
                                ),
                            ) {
                                Text("改用 6 位同步码连接")
                            }
                            if (cameraError == null) {
                                OutlinedButton(
                                    onClick = {
                                        runCatching {
                                            context.startActivity(
                                                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                                                    data = Uri.fromParts("package", context.packageName, null)
                                                },
                                            )
                                        }
                                    },
                                    modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp),
                                    shape = RoundedCornerShape(12.dp),
                                    border = BorderStroke(1.dp, colors.border),
                                ) {
                                    Text("前往系统设置开启相机权限", color = colors.textPrimary)
                                }
                            }
                        }
                    }
                }
            }

            // Top overlay bar: Close + Title + Flash toggle
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .align(Alignment.TopCenter)
                    .statusBarsPadding()
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Surface(
                    shape = CircleShape,
                    color = Color.Black.copy(alpha = 0.52f),
                ) {
                    IconButton(onClick = onDismiss) {
                        Icon(
                            MemoWeaveIcons.Close,
                            contentDescription = "关闭扫码",
                            tint = Color.White,
                            modifier = Modifier.size(22.dp),
                        )
                    }
                }
                Text(
                    "扫码连接电脑",
                    style = MaterialTheme.typography.titleMedium.copy(
                        color = Color.White,
                        fontWeight = FontWeight.SemiBold,
                    ),
                )
                if (hasCameraPermission && cameraError == null && hasFlash) {
                    Surface(
                        shape = CircleShape,
                        color = if (torchEnabled) colors.brand.copy(alpha = 0.9f) else Color.Black.copy(alpha = 0.52f),
                    ) {
                        IconButton(
                            onClick = {
                                val next = !torchEnabled
                                runCatching {
                                    boundCamera?.cameraControl?.enableTorch(next)
                                    torchEnabled = next
                                }
                            },
                        ) {
                            Icon(
                                if (torchEnabled) MemoWeaveIcons.FlashOn else MemoWeaveIcons.FlashOff,
                                contentDescription = if (torchEnabled) "关闭手电筒" else "开启手电筒",
                                tint = Color.White,
                                modifier = Modifier.size(20.dp),
                            )
                        }
                    }
                } else {
                    Spacer(Modifier.size(48.dp))
                }
            }

            // Bottom scan hint & fallback button when camera is active
            if (hasCameraPermission && cameraError == null) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .align(Alignment.BottomCenter)
                        .navigationBarsPadding()
                        .padding(horizontal = 24.dp, vertical = 28.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Surface(
                        shape = RoundedCornerShape(99.dp),
                        color = if (invalidQrHint) Color(0xD978350F) else Color.Black.copy(alpha = 0.62f),
                        border = BorderStroke(
                            1.dp,
                            if (invalidQrHint) Color(0xFFFDE68A).copy(alpha = 0.7f) else Color.White.copy(alpha = 0.16f),
                        ),
                    ) {
                        Text(
                            text = if (invalidQrHint) {
                                "非织记配对码，请扫描电脑端「织记」配对二维码"
                            } else {
                                "对准电脑端「织记」配对二维码"
                            },
                            style = MaterialTheme.typography.bodyMedium.copy(
                                color = Color.White,
                                fontWeight = FontWeight.Medium,
                            ),
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 9.dp),
                            textAlign = TextAlign.Center,
                        )
                    }
                    Text(
                        "识别成功后将一键完成持久配对并自动同步",
                        style = MaterialTheme.typography.bodySmall,
                        color = Color.White.copy(alpha = 0.78f),
                        textAlign = TextAlign.Center,
                    )
                    TextButton(
                        onClick = onUseShortCode,
                        colors = ButtonDefaults.textButtonColors(contentColor = Color.White),
                    ) {
                        Text("改用 6 位同步码连接")
                    }
                }
            }
        }
    }
}

@Composable
private fun QrViewfinderOverlay(
    accentColor: Color,
    modifier: Modifier = Modifier,
) {
    val transition = rememberInfiniteTransition(label = "qr-beam")
    val beamProgress by transition.animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 2200, easing = LinearEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "beam-y",
    )

    Canvas(
        modifier = modifier.graphicsLayer {
            compositingStrategy = CompositingStrategy.Offscreen
        },
    ) {
        val frameSize = minOf(size.width * 0.68f, 260.dp.toPx())
        val left = (size.width - frameSize) / 2f
        val top = (size.height - frameSize) / 2f - 28.dp.toPx()
        val rect = Rect(left, top, left + frameSize, top + frameSize)
        val radius = 20.dp.toPx()

        // Dim outer area
        drawRect(color = Color.Black.copy(alpha = 0.56f))

        // Clear viewfinder hole
        drawRoundRect(
            color = Color.Transparent,
            topLeft = rect.topLeft,
            size = rect.size,
            cornerRadius = CornerRadius(radius, radius),
            blendMode = BlendMode.Clear,
        )

        // Subtle inner border
        drawRoundRect(
            color = Color.White.copy(alpha = 0.25f),
            topLeft = rect.topLeft,
            size = rect.size,
            cornerRadius = CornerRadius(radius, radius),
            style = Stroke(width = 1.dp.toPx()),
        )

        // Crisp glowing corner brackets
        val cornerLen = 28.dp.toPx()
        val strokePx = 3.5.dp.toPx()
        val cornerStroke = Stroke(width = strokePx, cap = StrokeCap.Round)
        val cPath = Path().apply {
            // Top-left
            moveTo(rect.left, rect.top + cornerLen)
            lineTo(rect.left, rect.top + radius)
            quadraticTo(rect.left, rect.top, rect.left + radius, rect.top)
            lineTo(rect.left + cornerLen, rect.top)
            // Top-right
            moveTo(rect.right - cornerLen, rect.top)
            lineTo(rect.right - radius, rect.top)
            quadraticTo(rect.right, rect.top, rect.right, rect.top + radius)
            lineTo(rect.right, rect.top + cornerLen)
            // Bottom-right
            moveTo(rect.right, rect.bottom - cornerLen)
            lineTo(rect.right, rect.bottom - radius)
            quadraticTo(rect.right, rect.bottom, rect.right - radius, rect.bottom)
            lineTo(rect.right - cornerLen, rect.bottom)
            // Bottom-left
            moveTo(rect.left + cornerLen, rect.bottom)
            lineTo(rect.left + radius, rect.bottom)
            quadraticTo(rect.left, rect.bottom, rect.left, rect.bottom - radius)
            lineTo(rect.left, rect.bottom - cornerLen)
        }
        drawPath(path = cPath, color = accentColor, style = cornerStroke)

        // Subtle animated horizontal scan beam inside frame
        val pad = 16.dp.toPx()
        val beamY = rect.top + pad + (rect.height - pad * 2f) * beamProgress
        drawLine(
            brush = Brush.horizontalGradient(
                colors = listOf(
                    Color.Transparent,
                    accentColor.copy(alpha = 0.85f),
                    Color.White.copy(alpha = 0.95f),
                    accentColor.copy(alpha = 0.85f),
                    Color.Transparent,
                ),
                startX = rect.left + pad,
                endX = rect.right - pad,
            ),
            start = Offset(rect.left + pad, beamY),
            end = Offset(rect.right - pad, beamY),
            strokeWidth = 2.5.dp.toPx(),
            cap = StrokeCap.Round,
        )
    }
}
