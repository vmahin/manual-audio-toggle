package com.manualaudiotoggle

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Spacer

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            val version = remember { MatCore.getVersion() }
            var enabled by remember { mutableStateOf(false) }

            androidx.compose.material3.Surface {
                androidx.compose.foundation.layout.Column(
                    modifier = Modifier.fillMaxSize(),
                    verticalArrangement = androidx.compose.foundation.layout.Arrangement.Center,
                    horizontalAlignment = androidx.compose.ui.Alignment.CenterHorizontally
                ) {
                    Text(text = "Manual Audio Toggle v$version", fontSize = 24.sp)
                    androidx.compose.foundation.layout.Spacer(modifier = Modifier.padding(16.dp))
                    Button(onClick = {
                        enabled = MatCore.toggleAudio(!enabled)
                    }) {
                        Text(text = if (enabled) "Enabled" else "Disabled", fontSize = 20.sp)
                    }
                }
            }
        }
    }
}