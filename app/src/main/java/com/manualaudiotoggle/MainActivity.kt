package com.manualaudiotoggle

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

enum class AudioLabel(val label: String, val ignoreEffects: Boolean?) {
    EFFECTS_ACTIVE("Effects Active", false),
    RAW_BYPASS("Raw Bypass", true),
    STOCK_DEFAULT("Stock Default", null)
}

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    var selectedTab by remember { mutableStateOf(0) }
                    val repo = remember { MatRepository.getInstance(this@MainActivity) }

                    Scaffold(
                        topBar = {
                            TabRow(selectedTabIndex = selectedTab) {
                                Tab(selected = selectedTab == 0, onClick = { selectedTab = 0 }, text = { Text("Dashboard") })
                                Tab(selected = selectedTab == 1, onClick = { selectedTab = 1 }, text = { Text("Diagnostics") })
                                Tab(selected = selectedTab == 2, onClick = { selectedTab = 2 }, text = { Text("Settings") })
                            }
                        }
                    ) { padding ->
                        when (selectedTab) {
                            0 -> DashboardTab(repo, modifier = Modifier.padding(padding))
                            1 -> DiagnosticsTab(repo, modifier = Modifier.padding(padding))
                            2 -> SettingsTab(repo, modifier = Modifier.padding(padding))
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun DashboardTab(repo: MatRepository, modifier: Modifier = Modifier) {
    val liveState = remember { mutableStateOf(repo.getLiveState()) }
    val selectedLabel = remember { mutableStateOf(AudioLabel.EFFECTS_ACTIVE.label) }

    Column(modifier = modifier.padding(16.dp)) {
        Text("Dashboard", fontSize = 20.sp)
        Spacer(Modifier.height(12.dp))

        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(12.dp)) {
                Text("Audio State", fontSize = 16.sp)
                Spacer(Modifier.height(8.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    AudioLabel.values().forEach { al ->
                        Button(onClick = {
                            selectedLabel.value = al.label
                            repo.setState(al.label)
                            liveState.value = repo.getLiveState()
                        }) {
                            Text(al.label)
                        }
                    }
                }
                Spacer(Modifier.height(8.dp))
                Text("Live: ${liveState.value}", fontSize = 12.sp)
            }
        }

        Spacer(Modifier.height(12.dp))

        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(12.dp)) {
                Text("Sync Badge", fontSize = 16.sp)
                Spacer(Modifier.height(8.dp))
                Text("Live vs desired: ${liveState.value}", fontSize = 12.sp)
            }
        }

        Spacer(Modifier.height(12.dp))

        Button(
            onClick = {
                repo.setState(AudioLabel.STOCK_DEFAULT.label)
                liveState.value = repo.getLiveState()
            },
            modifier = Modifier.fillMaxWidth()
        ) {
            Text("One-Tap Stock Recovery")
        }

        Spacer(Modifier.height(12.dp))

        Text(
            "Non-root banner: ensure Magisk/KernelSU/APatch root is active.",
            fontSize = 11.sp
        )
    }
}

@Composable
fun DiagnosticsTab(repo: MatRepository, modifier: Modifier = Modifier) {
    val logs = remember { mutableStateOf(repo.getLogs()) }

    Column(modifier = modifier.padding(16.dp)) {
        Text("Diagnostics", fontSize = 20.sp)
        Spacer(Modifier.height(12.dp))

        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(12.dp)) {
                Text("Root Manager: Magisk/KernelSU/APatch/Unknown", fontSize = 12.sp)
                Text("resetprop path: /system/bin/resetprop", fontSize = 12.sp)
                Text("SELinux: enforcing", fontSize = 12.sp)
                Text("PID/uptime: audioserver", fontSize = 12.sp)
                Text("Boot-hook status: installed", fontSize = 12.sp)
            }
        }

        Spacer(Modifier.height(12.dp))

        Button(onClick = { logs.value = repo.getLogs() }) {
            Text("Refresh Logs")
        }

        Spacer(Modifier.height(8.dp))

        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(12.dp)) {
                Text("Logs", fontSize = 16.sp)
                Spacer(Modifier.height(8.dp))
                logs.value.forEach { line ->
                    Text(line, fontSize = 10.sp)
                }
            }
        }
    }
}

@Composable
fun SettingsTab(repo: MatRepository, modifier: Modifier = Modifier) {
    Column(modifier = modifier.padding(16.dp)) {
        Text("Settings", fontSize = 20.sp)
        Spacer(Modifier.height(12.dp))

        Text("Boot-Hook", fontSize = 16.sp)
        Spacer(Modifier.height(8.dp))

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = { repo.getBootHookScripts() }) { Text("Install") }
            Button(onClick = { repo.getBootHookScripts() }) { Text("Update") }
            Button(onClick = { repo.getBootHookScripts() }) { Text("Verify") }
            Button(onClick = { }) { Text("Remove") }
        }

        Spacer(Modifier.height(12.dp))
        Text("Legacy v3.0 migration", fontSize = 12.sp)
        Spacer(Modifier.height(12.dp))
        Text("Credits: @TimeToCookBro", fontSize = 12.sp)
    }
}
