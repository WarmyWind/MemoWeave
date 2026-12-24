package memoweave.capture

import android.content.Context
import android.media.*
import android.os.ParcelFileDescriptor
import android.system.Os
import android.system.OsConstants
import java.io.File
import java.nio.ByteOrder
import java.util.UUID

/** Android's actual Opus encoder and Ogg muxer. The seekable scratch inode is unlinked before writing. */
class OpusEncoder(private val context:Context,private val fault:((String)->Unit)?=null) {
    fun encode(samples:ShortArray):ByteArray {
        require(samples.isNotEmpty() && samples.size<=480000)
        val name=File(context.cacheDir,"opus-${UUID.randomUUID()}.tmp")
        val descriptor=ParcelFileDescriptor.open(name,ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_READ_WRITE or ParcelFileDescriptor.MODE_TRUNCATE)
        check(name.delete())
        descriptor.use {fd->
            val codec=MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS)
            val muxer=MediaMuxer(fd.fileDescriptor,MediaMuxer.OutputFormat.MUXER_OUTPUT_OGG)
            var started=false
            try {
                val format=MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_OPUS,16000,1).apply {
                    setInteger(MediaFormat.KEY_BIT_RATE,24000);setInteger(MediaFormat.KEY_MAX_INPUT_SIZE,4096)
                }
                codec.configure(format,null,null,MediaCodec.CONFIGURE_FLAG_ENCODE);codec.start()
                val info=MediaCodec.BufferInfo();var position=0;var inputDone=false;var outputDone=false;var track=-1
                val deadline=android.os.SystemClock.elapsedRealtime()+15000
                while(!outputDone) {
                    check(android.os.SystemClock.elapsedRealtime()<deadline){"local Opus encoding timed out"}
                    if(!inputDone) {
                        val index=codec.dequeueInputBuffer(10000)
                        if(index>=0) {
                            val buffer=requireNotNull(codec.getInputBuffer(index)).order(ByteOrder.LITTLE_ENDIAN);buffer.clear()
                            val count=minOf(samples.size-position,buffer.remaining()/2,2048)
                            for(i in 0 until count)buffer.putShort(samples[position+i])
                            val timestamp=position*1000000L/16000;position+=count;inputDone=position==samples.size
                            codec.queueInputBuffer(index,0,count*2,timestamp,if(inputDone)MediaCodec.BUFFER_FLAG_END_OF_STREAM else 0)
                        }
                    }
                    var index=codec.dequeueOutputBuffer(info,10000)
                    while(index>=0) {
                        if(info.size>0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG==0) {
                            check(started);val buffer=requireNotNull(codec.getOutputBuffer(index));buffer.position(info.offset);buffer.limit(info.offset+info.size)
                            muxer.writeSampleData(track,buffer,info)
                            fault?.invoke("encoding")
                        }
                        outputDone=info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM!=0
                        codec.releaseOutputBuffer(index,false);index=if(outputDone)MediaCodec.INFO_TRY_AGAIN_LATER else codec.dequeueOutputBuffer(info,0)
                    }
                    if(index==MediaCodec.INFO_OUTPUT_FORMAT_CHANGED){check(!started);track=muxer.addTrack(codec.outputFormat);muxer.start();started=true}
                }
                check(started);muxer.stop();started=false
                val length=Os.lseek(fd.fileDescriptor,0,OsConstants.SEEK_END);require(length in 1..2_000_000)
                Os.lseek(fd.fileDescriptor,0,OsConstants.SEEK_SET)
                return ParcelFileDescriptor.AutoCloseInputStream(ParcelFileDescriptor.dup(fd.fileDescriptor)).use {it.readBytes()}.also {require(it.take(4).toByteArray().contentEquals("OggS".toByteArray()))}
            }finally {
                try{codec.stop()}catch(_:Exception){};codec.release()
                if(started)try{muxer.stop()}catch(_:Exception){};muxer.release()
            }
        }
    }
}
