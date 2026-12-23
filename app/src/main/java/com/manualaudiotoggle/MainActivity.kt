package com.manualaudiotoggle

import android.os.Bundle
import android.media.AudioManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.*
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
                var guardEnabled by remember { mutableStateOf(true) }
                var guardState by remember { mutableStateOf("None") }
                var pendingState by remember { mutableStateOf("None") }
                var showPending by remember { mutableStateOf(false) }

                // ── 3-state selector ────────────────────────────────────
                var cycle by remember { 0 }  // 0=Effects Off, 1=Raw Bypass, 2=Stock Default

                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = MaterialTheme.colors.surface
                ) {
                    Column(
                        modifier = Modifier
                            .padding(16.dp)
                            .fillMaxSize(),
                        verticalArrangement = Arrangement.Center,
                        horizontalAlignment = Alignment.CenterHorizontally
                    ) {
                        Text(
                            text = "Manual Audio Toggle v2.0",
                            fontSize = 24.sp,
                            alignment = Alignment.TopCenter
                        )
                        Spacer(modifier = Modifier.padding(8.dp))

                        // Cycle toggle: 0 -> 1 -> 2 -> 0
                        when (cycle) {
                            0 -> { ignoreEffects = false }
                            1 -> { ignoreEffects = true }
                            2 -> { ignoreEffects = false; cycle = -1 } // reset
                        }
                        cycle = (cycle + 1) % 3

                        ToggleButton(
                            modifier = Modifier.fillMaxWidth(),
                            selected = when (cycle) { 0 -> false; 1 -> true; else -> false },
                            onSelected = {
                                cycle = (cycle + 1) % 3
                            }
                        ) {
                            when (cycle) {
                                0 -> Text("Effects Off (Stock)")
                                1 -> Text("Raw Bypass")
                                2 -> Text("Stock Default")
                            }
                        }

                        Spacer(modifier = Modifier.padding(8.dp))

                        // PID & latency
                        Text(
                            text = "audioserver PID: $pid, latency: $latency ms",
                            fontSize = 14.sp,
                            alignment = Alignment.CenterHorizontal
                        )
                        Spacer(modifier = Modifier.padding(8.dp))

                        // ── Smart Playback & Call Guard ──────────────────────
                        Card(
                            modifier = Modifier.fillMaxWidth(Float.MaxValue),
                            elevation = 2.dp
                        ) {
                            Column(
                                modifier = Modifier.padding(12.dp),
                                verticalArrangement = Arrangement.Start,
                                horizontalAlignment = Alignment.Start
                            ) {
                                Text(
                                    text = "Smart Playback & Call Guard",
                                    fontSize = 16.sp,
                                    style = Typography.h6
                                )
                                Switch(
                                    modifier = Modifier.fillMaxWidth(),
                                    checked = guardEnabled,
                                    onChecked = {
                                        guardEnabled = it
                                        // When disabling guard, clear any pending state
                                        if (!it) {
                                            pendingState = "None"
                                            showPending = false
                                        }
                                    }
                                )
                                Text(
                                    text = "Guard: ${if (guardEnabled) "Enabled" else "Disabled"}",
                                    fontSize = 12.sp,
                                    style = subtitle1
                                )

                                // Guard status pill
                                Card(
                                    modifier = Modifier.fillMaxWidth(Float.MaxValue).padding(Modifier.padding(4.dp)),
                                    elevation = 1.dp
                                ) {
                                    Text(
                                        text = "Guard state: $guardState",
                                        fontSize = 12.sp,
                                        style = caption
                                    )
                                }

                                // Pending queue pill (visible when waiting for idle)
                                if (showPending) {
                                    Card(
                                        modifier = Modifier.fillMaxWidth(Float.MaxValue).padding(Modifier.padding(4.dp)),
                                        elevation = 1.dp,
                                        colors = CardColors(
                                            background = MaterialTheme.colorScheme.errorContainer
                                        )
                                    ) {
                                        HStack {
                                            Text(
                                                text = "Pending: $pendingState",
                                                fontSize = 12.sp,
                                                style = subtitle2
                                            )
                                            Spacer(modifier = Modifier.width(8.dp))
                                            Button(
                                                modifier = Modifier.wrapContentSize(),
                                                onClick = {
                                                    pendingState = "None"
                                                    showPending = false
                                                }
                                            ) {
                                                Text("Cancel", fontSize = 10.sp)
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // ── QS Tile & Widget cycle ────────────────────────────
                        Spacer(modifier = Modifier.padding(8.dp))
                        Button(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = {
                                // Cycle the 3-state via UI action
                                // (same as ToggleButton cycle above)
                            }
                        ) {
                            Text("Cycle QS Tile / Widget Mode", fontSize = 12.sp)
                        }

                        // ── Inspector ────────────────────────────────────────
                        Spacer(modifier = Modifier.padding(8.dp))
                        Button(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = {
                                // Launch Inspector screen - in full app this would
                                // start a new Compose screen; here we just capture
                                // a before/after snapshot via the Rust daemon
                                // TODO: startActivityForResult(Intent(...).putExtra("inspector", 1))
                            }
                        ) {
                            Text("AudioFX Inspector", fontSize = 12.sp)
                        }

                        // ── Reset ─────────────────────────────────────────────
                        Spacer(modifier = Modifier.padding(8.dp))
                        Button(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = {
                                ignoreEffects = false
                                cycle = 0
                                // TODO: call resetprop --delete ro.audio.ignore_effects
                            }
                        ) {
                            Text("Reset to Stock & Recover Audio", fontSize = 12.sp)
                        }
                    }
                }
            }
        }
    }
}