package memoweave.security

import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.CancellationSignal
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import memoweave.ui.theme.MemoWeaveIcons
import memoweave.ui.theme.MemoWeaveTheme

object AppLockGate {
    private const val ALLOWED_AUTHENTICATORS =
        BiometricManager.Authenticators.BIOMETRIC_STRONG or
            BiometricManager.Authenticators.BIOMETRIC_WEAK or
            BiometricManager.Authenticators.DEVICE_CREDENTIAL

    fun isDeviceSecure(context: Context): Boolean =
        runCatching {
            context.getSystemService(KeyguardManager::class.java)?.isDeviceSecure == true
        }.getOrDefault(false)

    fun authenticate(
        context: Context,
        onStarted: () -> Unit = {},
        onSuccess: () -> Unit,
        onFailure: (String) -> Unit,
    ): CancellationSignal? {
        if (!isDeviceSecure(context)) {
            onSuccess()
            return null
        }
        val cancellation = CancellationSignal()
        return try {
            val prompt = BiometricPrompt.Builder(context)
                .setTitle("解锁织记")
                .setSubtitle("验证指纹、面容或锁屏密码以访问本地记忆与时间线")
                .setAllowedAuthenticators(ALLOWED_AUTHENTICATORS)
                .build()
            onStarted()
            prompt.authenticate(
                cancellation,
                context.mainExecutor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult?) {
                        onSuccess()
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence?) {
                        val message = when (errorCode) {
                            BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED,
                            BiometricPrompt.BIOMETRIC_ERROR_CANCELED,
                            -> "已取消验证，请点击「立即解锁」继续"
                            BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT,
                            BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT_PERMANENT,
                            -> "验证尝试次数过多，请稍后或改用锁屏密码解锁"
                            else -> errString?.toString()?.takeIf { it.isNotBlank() }
                                ?: "身份验证未完成，请重试"
                        }
                        onFailure(message)
                    }

                    override fun onAuthenticationFailed() {
                        onFailure("未识别到匹配的生物特征，请重试或改用锁屏密码")
                    }
                },
            )
            cancellation
        } catch (_: Throwable) {
            onFailure("系统生物识别窗口暂不可用，请重试")
            null
        }
    }
}

@Composable
fun AppLockOverlay(
    errorMessage: String?,
    onUnlockClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.background)
            .systemBarsPadding()
            .padding(horizontal = 28.dp),
        contentAlignment = Alignment.Center,
    ) {
        Card(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(22.dp),
            colors = CardDefaults.cardColors(containerColor = colors.surface),
            border = BorderStroke(1.dp, colors.border),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 24.dp, vertical = 28.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(64.dp)
                        .clip(CircleShape)
                        .background(colors.brandSoft),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        MemoWeaveIcons.Lock,
                        contentDescription = null,
                        tint = colors.brand,
                        modifier = Modifier.size(30.dp),
                    )
                }
                Text(
                    "织记已锁定",
                    style = MaterialTheme.typography.headlineSmall.copy(
                        fontWeight = FontWeight.SemiBold,
                        color = colors.textPrimary,
                    ),
                )
                Text(
                    "已隐藏本地时间线、知识库与离线语音草稿。请验证指纹、面容或设备锁屏密码以继续。",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.textSecondary,
                    textAlign = TextAlign.Center,
                )
                errorMessage?.takeIf { it.isNotBlank() }?.let { msg ->
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(10.dp),
                        color = colors.amberSurface,
                        border = BorderStroke(1.dp, colors.amberBorder),
                    ) {
                        Text(
                            msg,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.amberText,
                            textAlign = TextAlign.Center,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                        )
                    }
                }
                Spacer(Modifier.height(4.dp))
                Button(
                    onClick = onUnlockClick,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 50.dp),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.brand,
                        contentColor = colors.onBrand,
                    ),
                ) {
                    Icon(MemoWeaveIcons.Lock, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(
                        "立即解锁",
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    )
                }
            }
        }
    }
}

@Composable
fun AppLockSettingsCard(
    enabled: Boolean,
    deviceSecure: Boolean,
    feedbackMessage: String?,
    onToggleEnabled: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MemoWeaveTheme.colors

    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = colors.surface),
        border = BorderStroke(1.dp, if (enabled) colors.brandBorder else colors.border),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    MemoWeaveIcons.Lock,
                    contentDescription = null,
                    tint = if (enabled) colors.brand else colors.textMuted,
                    modifier = Modifier.size(18.dp),
                )
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        "生物识别 / 锁屏密码保护",
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontWeight = FontWeight.SemiBold,
                            color = colors.textPrimary,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        if (enabled) "启动或从后台切回时需解锁后查看内容" else "默认关闭，开启后可保护本地缓存与转写隐私",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.textSecondary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Switch(
                    checked = enabled,
                    onCheckedChange = onToggleEnabled,
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = colors.onBrand,
                        checkedTrackColor = colors.brand,
                        uncheckedThumbColor = Color.White,
                        uncheckedTrackColor = colors.switchUncheckedTrack,
                        uncheckedBorderColor = Color.Transparent,
                    ),
                )
            }

            Surface(
                shape = RoundedCornerShape(99.dp),
                color = when {
                    !deviceSecure -> colors.amberSurface
                    enabled -> colors.greenSurface
                    else -> colors.surfaceMuted
                },
            ) {
                Text(
                    when {
                        !deviceSecure -> "系统未设置锁屏密码（暂不可启用）"
                        enabled -> "应用锁已启用 · 支持生物识别与锁屏密码"
                        else -> "应用锁未启用"
                    },
                    style = MaterialTheme.typography.labelSmall.copy(
                        color = when {
                            !deviceSecure -> colors.amberText
                            enabled -> colors.green
                            else -> colors.textSecondary
                        },
                        fontWeight = FontWeight.Medium,
                    ),
                    modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            val warning = feedbackMessage ?: if (!deviceSecure) AppLockStore.DEVICE_NOT_SECURE_MESSAGE else null
            warning?.takeIf { it.isNotBlank() }?.let { msg ->
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    color = colors.amberSurface,
                    border = BorderStroke(1.dp, colors.amberBorder),
                ) {
                    Text(
                        msg,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.amberText,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                    )
                }
            }
        }
    }
}
