package com.manualaudiotoggle

object MatCore {
    init {
        System.loadLibrary("mat_core")
    }

    external fun toggleAudio(enabled: Boolean): Boolean

    external fun getVersion(): String
}