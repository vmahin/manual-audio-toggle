package com.manualaudiotoggle

object MatCore {
    companion object {
        init {
            System.loadLibrary("mat_core")
        }

        @JvmName("toggleAudio")
        external fun toggleAudio(enabled: Boolean): Boolean

        @JvmName("getVersion")
        external fun getVersion(): String
    }
}