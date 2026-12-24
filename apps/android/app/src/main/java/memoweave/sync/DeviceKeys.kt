package memoweave.sync

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey

/** Non-exportable AndroidKeyStore key. No default JCA generator without an explicit keystore alias. */
object DeviceKeys {
    private const val ALIAS="memoweave.device.ed25519.v1"
    @Synchronized fun identity():KeyPair {
        val store=KeyStore.getInstance("AndroidKeyStore").apply {load(null)}
        if(store.containsAlias(ALIAS))return KeyPair(store.getCertificate(ALIAS).publicKey,store.getKey(ALIAS,null) as PrivateKey)
        return KeyPairGenerator.getInstance("Ed25519","AndroidKeyStore").apply {
            initialize(KeyGenParameterSpec.Builder(ALIAS,KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY)
                .setAlgorithmParameterSpec(java.security.spec.ECGenParameterSpec("ed25519")).setDigests(KeyProperties.DIGEST_NONE).build())
        }.generateKeyPair()
    }
}
