package dev.rocx.pro

import android.app.Activity
import android.content.Context
import android.security.KeyChain
import java.security.cert.X509Certificate

/**
 * Certificate metadata loaded from an Android [KeyChain] alias.
 */
data class KeyChainCertificateSummary(
    val alias: String,
    val commonName: String,
    val subjectDn: String,
    val issuerDn: String,
    val certificatePem: String,
    val keyAlgorithm: String,
    val chainLength: Int,
)

/**
 * Integrates Android [KeyChain] (hardware-backed & MDM-provisioned keys) and PKCS#12
 * (`.p12` / `.pfx`) bundles for offline X.509 document signing.
 */
object KeyChainSigner {
    private val SUPPORTED_KEY_TYPES = arrayOf("RSA", "EC")

    /**
     * Prompts the user to select an X.509 signing certificate alias from Android [KeyChain].
     */
    fun choosePrivateKeyAlias(
        activity: Activity,
        preselectedAlias: String? = null,
        onAliasSelected: (String?) -> Unit,
    ) {
        KeyChain.choosePrivateKeyAlias(
            activity,
            { alias -> onAliasSelected(alias) },
            SUPPORTED_KEY_TYPES,
            null,
            null,
            preselectedAlias,
        )
    }

    /**
     * Loads the leaf X.509 certificate summary for [alias] from [KeyChain]. Must be called off the
     * main thread.
     */
    fun loadCertificateSummary(
        context: Context,
        alias: String,
    ): Result<KeyChainCertificateSummary> = runCatching {
        require(alias.isNotBlank()) { "KeyChain alias must not be blank" }
        val chain = KeyChain.getCertificateChain(context, alias)
            ?: throw IllegalStateException("No certificate chain found for KeyChain alias '$alias'")
        val leaf: X509Certificate = chain.firstOrNull()
            ?: throw IllegalStateException("Empty certificate chain for KeyChain alias '$alias'")
        val subjectDn = leaf.subjectX500Principal.name
        KeyChainCertificateSummary(
            alias = alias,
            commonName = Pkcs12ValidationHelper.extractCommonName(subjectDn),
            subjectDn = subjectDn,
            issuerDn = leaf.issuerX500Principal.name,
            certificatePem = Pkcs12ValidationHelper.certificateToPem(leaf),
            keyAlgorithm = leaf.publicKey.algorithm,
            chainLength = chain.size,
        )
    }

    /**
     * Signs [payload] using the private key stored under [alias] in Android [KeyChain].
     * Must be called off the main thread.
     */
    fun signWithAlias(
        context: Context,
        alias: String,
        payload: ByteArray,
        digestAlgorithm: String = "sha256",
    ): Result<X509SignResult> = runCatching {
        require(alias.isNotBlank()) { "KeyChain alias must not be blank" }
        val privateKey = KeyChain.getPrivateKey(context, alias)
            ?: throw IllegalStateException("KeyChain private key unavailable for alias '$alias'")
        Pkcs12ValidationHelper.signBytes(
            privateKey = privateKey,
            payload = payload,
            digestAlgorithm = digestAlgorithm,
        )
    }

    fun validatePkcs12(
        bytes: ByteArray,
        password: CharArray = CharArray(0),
    ): Result<Pkcs12BundleSummary> = Pkcs12ValidationHelper.validateAndInspectPkcs12(bytes, password)

    fun signWithPkcs12(
        bytes: ByteArray,
        password: CharArray,
        payload: ByteArray,
        digestAlgorithm: String = "sha256",
    ): Result<X509SignResult> = Pkcs12ValidationHelper.signWithPkcs12(
        bytes = bytes,
        password = password,
        payload = payload,
        digestAlgorithm = digestAlgorithm,
    )
}
