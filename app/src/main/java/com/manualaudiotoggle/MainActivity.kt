package com.manualaudiotoggle

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ToggleButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme {
                var (ignoreEffects, desired) by remember { mutableStateOf(false) }
                var (pid, latency) by remember { mutableStateOf("–", "–") }
                var (bootStatus) by remember { mutableStateOf("Unknown") }

                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = MaterialTheme.colors.surface
                ) {
                    Column(
                        modifier = Modifier
                            .padding(16.dp)
                            .fillMaxSize(),
                        verticalArrangement = androidx.compose.foundation.layout.Arrangement.Center,
                        horizontalAlignment = androidx.compose.ui.Alignment.CenterHorizontally
                    ) {
                        Text(
                            text = "Manual Audio Toggle v1.0",
                            fontSize = 24.sp,
                            alignment = Alignment.TopCenter
                        )
                        androidx.compose.foundation.layout.Spacer(modifier = Modifier.padding(8.dp))

                        // 3-state selector
                        ToggleButton(
                            modifier = Modifier.fillMaxWidth(),
                            selected = ignoreEffects,
                            onSelected = {
                                // Cycle: false -> true -> unset -> false
                                when (ignoreEffects) {
                                    false -> { ignoreEffects = true }
                                    true -> { ignoreEffects = false } // Stock Default
                                    else -> { ignoreEffects = false }
                                }
                            },
                            enabled = true
                        ) {
                            when (ignoreEffects) {
                                false -> Text("Effects Off (Stock)")
                                true -> Text("Raw Bypass")
                                else -> Text("Stock Default")
                            }
                        }

                        androidx.compose.foundation.layout.Spacer(modifier = Modifier.padding(8.dp))

                        // PID & latency display
                        Text(
                            text = "audioserver PID: $pid, toggle latency: $latency ms",
                            fontSize = 14.sp,
                            alignment = Alignment.CenterHorizontal
                        )

                        androidx.compose.foundation.layout.Spacer(modifier = Modifier.padding(8.dp))

                        // Diagnostics button
                        Button(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = {
                                // In real app: launch diagnostics screen
                            }
                        ) {
                            Text("Diagnostics")
                        }

                        androidx.compose.foundation.layout.Spacer(modifier = Modifier.padding(8.dp))

                        // Reset button
                        Button(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = {
                                // Reset to Stock Default
                                ignoreEffects = false
                                // TODO: Call resetprop --delete ro.audio.ignore_effects
                            }
                        ) {
                            Text("Reset to Stock & Recover Audio")
                        }
                    }
                }
            }
        }
    }
}