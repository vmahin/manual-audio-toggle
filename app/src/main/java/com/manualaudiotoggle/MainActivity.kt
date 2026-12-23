package com.manualaudiotoggle

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.widget.Button
import android.widget.CompoundButton
import android.widget.Switch
import android.widget.Toast
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.uiunit.dp
import androidx.compose.uiunit.sp
import java.util.concurrent.ConcurrentHashMap

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme {
                // State for 3-state selector
                var (ignoreEffects, desired) by remember { mutableStateOf(false) }
                var cycle by remember { 0 }  // 0=Effects Off, 1=Raw Bypass, 2=Stock Default

                // ── Auto-Rules state ────────────────────────────────────
                var autoRulesEnabled by remember { mutableStateOf(false) }
                var rules by remember { mutableStateOf(emptyList<AutoRule>()) }
                var defaultRestore by remember { mutableStateOf(AutoState.EffectsActive) }
                var cooldownBy remember { mutableStateOf(15) }  // seconds, default 15s
                var isCoolingDown by remember { mutableStateOf(false) }
                var cooldownEndTime by remember { mutableStateOf<Long>(0L) }
                var isCoolingDownVisible by remember { mutableStateOf(false) }

                // Pending queue state
                var pendingState by remember { mutableStateOf<PendingState?>(null) }
                var showPending by remember { mutableStateOf(false) }

                // Usage Access permission status
                var usageAccessGranted by remember { mutableStateOf(false) }
                var showingUsageAccessSettings = remember { false }

                // ── 3-state selector ────────────────────────────────────
                when (cycle) {
                    0 -> { ignoreEffects = false }
                    1 -> { ignoreEffects = true }
                    2 -> { ignoreEffects = false; cycle = -1 }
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

                // ── Auto-Rules Card ───────────────────────────────────────
                Card(
                    modifier = Modifier.fillMaxWidth().padding(Modifier.padding(4.dp)),
                    elevation = 2.dp
                ) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.Start,
                        horizontalAlignment = Alignment.Start
                    ) {
                        Text(
                            text = "Auto-Rules",
                            fontSize = 16.sp,
                            style = Typography.h6
                        )

                        // Master toggle
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(Modifier.padding(4.dp)),
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Switch(
                                modifier = Modifier.weight(1f),
                                checked = autoRulesEnabled,
                                onChecked = {
                                    autoRulesEnabled = it
                                    if (!it) {
                                        // When disabling, clear rules and pending state
                                        rules = emptyList()
                                        pendingState = null
                                        showPending = false
                                    }
                                }
                            )
                            Text(
                                text = "Auto-Rules",
                                fontSize = 12.sp,
                                modifier = Modifier.weight(1f)
                            )
                        }

                        // Default restore state
                        OutlinedTextField(
                            value = when (defaultRestore) {
                                AutoState.EffectsActive -> "Effects Active"
                                AutoState.RawBypass -> "Raw Bypass"
                                AutoState.StockDefault -> "Stock Default"
                            },
                            readOnly = true,
                            modifier = Modifier.fillMaxWidth().padding(Modifier.padding(4.dp, 4.dp)),
                            onFocusChanged = { },
                            onClose = { }
                        ) {
                            Text(
                                text = "${when (defaultRestore) { AutoState.EffectsActive -> "Effects Active"; AutoState.RawBypass -> "Raw Bypass"; AutoState.StockDefault -> "Stock Default" }}",
                                fontSize = 12.sp
                            )
                        }

                        // Cooldown timer
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(Modifier.padding(4.dp)),
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Text(
                                text = "Cooldown: ${if (isCoolingDown) { cooldownBy }s remaining } else { "${cooldownBy}s" }",
                                fontSize = 12.sp
                            )
                            Button(
                                modifier = Modifier.wrapContentSize(),
                                onClick = {
                                    // Reset cooldown manually
                                    cooldownBy = 15
                                    isCoolingDownVisible = false
                                }
                            ) {
                                Text("Reset", fontSize = 10.sp)
                            }
                        }

                        // Pending queue pill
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
                                        text = "Pending: ${pendingState?.rule?.package_name ?: "None"} (${pendingState?.action})",
                                        fontSize = 12.sp,
                                        style = subtitle2
                                    )
                                    Spacer(modifier = Modifier.width(8.dp))
                                    Button(
                                        modifier = Modifier.wrapContentSize(),
                                        onClick = {
                                            pendingState = null
                                              showPending = false
                                        }
                                    ) {
                                        Text("Cancel", fontSize = 10.sp)
                                    }
                                }
                            }
                        }

                        // Searchable App Picker button
                        OutlinedButton(
                            modifier = Modifier.fillMaxWidth().padding(Modifier.padding(4.dp)),
                            onClick = {
                                // Deep link to Usage Access settings
                                showingUsageAccessSettings = true
                            }
                        ) {
                            Text("Add Rule (Usage Access Settings)", fontSize = 12.sp)
                        }

                        // Permission status
                        if (!usageAccessGranted) {
                            Text(
                                text = "Usage Access not granted — rules will not be applied",
                                fontSize = 12.sp,
                                style = subtitle2,
                                color = MaterialTheme.colorScheme.error
                            )
                        }

                        // Rule list
                        if (rules.isEmpty()) {
                            Text(
                                text = "No rules defined yet. Add a rule above.",
                                fontSize = 12.sp,
                                style = body2
                            )
                        } else {
                            Column(
                                modifier = Modifier.fillMaxSize(),
                                verticalArrangement = Arrangement.SpaceEvenly,
                                horizontalAlignment = Alignment.Start
                            ) {
                                rules.forEach { rule ->
                                    Card(
                                        modifier = Modifier.fillMaxWidth(),
                                        elevation = 1.dp
                                    ) {
                                        Column(
                                            modifier = Modifier.padding(8.dp),
                                            verticalArrangement = Arrangement.Center,
                                            horizontalAlignment = Alignment.Start
                                        ) {
                                            Row(
                                                modifier = Modifier.fillMaxWidth(),
                                                horizontalArrangement = Arrangement.SpaceBetween
                                            ) {
                                                Text(
                                                    text = "${rule.package_name}: ${when (rule.target_state) { AutoState.EffectsActive -> "Effects Active"; AutoState.RawBypass -> "Raw Bypass"; AutoState.StockDefault -> "Stock Default" }}",
                                                    fontSize = 14.sp
                                                )
                                                Button(
                                                    modifier = Modifier.wrapContentSize(),
                                                    onClick = {
                                                        // Toggle rule enable/disable
                                                        val updated = rules.map { r ->
                                            if (r.package_name == rule.package_name) {
                                                r.copy(enabled = !r.enabled)
                                            } else r
                                        }
                                        rules = updated
                                                    }
                                                ) {
                                                    Text("Toggle", fontSize = 10.sp)
                                                }
                                            }
                                            Button(
                                                modifier = Modifier.wrapContentSize(),
                                                onClick = {
                                                    // Delete rule
                                                    rules = rules.filter { it.package_name != rule.package_name }
                                                }
                                            ) {
                                                Text("Delete", fontSize = 10.sp, style = subtitle2)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // ── Call/Playback Guard status ────────────────────────────
                Card(
                    modifier = Modifier.fillMaxWidth().padding(Modifier.padding(4.dp)),
                    elevation = 2.dp
                ) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.Start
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
                                if (!it) {
                                    pendingState = null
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
                                            pendingState = null
                                              showPending = false
                                        }
                                    ) {
                                        Text("Cancel", fontSize = 10.sp)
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
                            }
                        ) {
                            Text("Cycle QS Tile / Widget Mode", fontSize = 12.sp)
                        }

                        // ── Inspector ────────────────────────────────────────
                        Spacer(modifier = Modifier.padding(8.dp))
                        Button(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = {
                                // Launch Inspector screen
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

// Data model classes

// Persisted rule state
enum AutoState {
    EffectsActive,
    RawBypass,
    StockDefault
}

data class AutoRule(
    val package_name: String,
    val target_state: AutoState,
    val enabled: Boolean = true,
    val cooldown_until: Long = 0,
    val default_restore: AutoState = AutoState.EffectsActive
)

// Pending queue state when Guard triggers
data class PendingState(
    val rule: AutoRule?,
    val action: String  // "call" | "recording" | "playback" | "manual_toggle"
)

// UI state for cooldown timer
@Composable
fun CooldownTimer(seconds: Int, onReset: () -> Unit) {
    var remaining by remember { mutableStateOf(seconds) }
    var isVisible by remember { mutableStateOf(false) }

    if (remaining > 0 && isVisible) {
        Text(text = "$remaining s remaining", fontSize = 12.sp)
    }

    Button(
        modifier = Modifier.wrapContentSize(),
        onClick = {
            isVisible = false
            onReset()
        }
    ) {
        Text("Reset", fontSize = 10.sp)
    }
}

// Extension for HStack (horizontal stack)
@Composable
fun HStack(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    Box(
        modifier = modifier
            .fillMaxHeight()
            .align(Alignment.CenterVertically)
    ) {
        content()
    }
}