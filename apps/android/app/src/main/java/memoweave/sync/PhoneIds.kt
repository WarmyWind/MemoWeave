package memoweave.sync
import android.content.Context
import android.provider.Settings
import java.util.UUID

/** Stable device ID is shared by capture and TLS; it is never regenerated on a sync reconnect. */
object PhoneIds {
    @Volatile private var cachedDevice:String?=null
    @Volatile private var cachedBoot:String?=null
    @Synchronized fun device(context:Context):String {
        cachedDevice?.let {return it}
        val prefs=context.getSharedPreferences("device-identity",Context.MODE_PRIVATE)
        return (prefs.getString("device-id",null)?:UUID.randomUUID().toString().also {check(prefs.edit().putString("device-id",it).commit())}).also {cachedDevice=it}
    }
    @Synchronized fun boot(context:Context):String {
        cachedBoot?.let {return it}
        val prefs=context.getSharedPreferences("device-identity",Context.MODE_PRIVATE)
        val count=Settings.Global.getInt(context.contentResolver,Settings.Global.BOOT_COUNT,-1)
        if(count>=0 && prefs.getInt("boot-count",-2)==count)prefs.getString("boot-id",null)?.let {cachedBoot=it;return it}
        return UUID.randomUUID().toString().also {check(prefs.edit().putInt("boot-count",count).putString("boot-id",it).commit());cachedBoot=it}
    }
}
