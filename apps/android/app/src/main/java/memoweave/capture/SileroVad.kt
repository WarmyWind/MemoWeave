package memoweave.capture

import ai.onnxruntime.*
import android.content.Context
import java.nio.FloatBuffer
import java.security.MessageDigest

/** Fixed 16k/512 publisher graph; recurrent state belongs to one capture stream. CPU only. */
class SileroVad(context: Context): AutoCloseable {
    private val environment=OrtEnvironment.getEnvironment()
    private val session:OrtSession
    private var hidden=FloatArray(128)
    private var cell=FloatArray(128)
    init {
        val model=context.assets.open("models/silero_vad.onnx").use {it.readBytes()}
        require(MessageDigest.getInstance("SHA-256").digest(model).joinToString(""){"%02x".format(it)}==SHA256)
        OrtSession.SessionOptions().use {options->options.setIntraOpNumThreads(1);options.setInterOpNumThreads(1);session=environment.createSession(model,options)}
        model.fill(0)
    }
    fun probability(samples:ShortArray,valid:Int):Float {
        require(samples.size==512 && valid in 1..512)
        val floats=FloatArray(512){if(it<valid)samples[it]/32768f else 0f}
        try {
            OnnxTensor.createTensor(environment,FloatBuffer.wrap(floats),longArrayOf(1,512)).use {x->
                OnnxTensor.createTensor(environment,FloatBuffer.wrap(hidden),longArrayOf(2,1,64)).use {h->
                    OnnxTensor.createTensor(environment,FloatBuffer.wrap(cell),longArrayOf(2,1,64)).use {c->
                        session.run(mapOf("x" to x,"h" to h,"c" to c)).use {output->
                            val probability=(output[0] as OnnxTensor).floatBuffer.get(0)
                            hidden.fill(0f);cell.fill(0f)
                            hidden=FloatArray(128).also {(output[1] as OnnxTensor).floatBuffer.get(it)}
                            cell=FloatArray(128).also {(output[2] as OnnxTensor).floatBuffer.get(it)}
                            require(probability.isFinite() && probability in 0f..1f);return probability
                        }
                    }
                }
            }
        }finally{floats.fill(0f)}
    }
    fun reset(){hidden.fill(0f);cell.fill(0f)}
    override fun close(){hidden.fill(0f);cell.fill(0f);session.close()}
    companion object {const val SHA256="9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6"}
}
