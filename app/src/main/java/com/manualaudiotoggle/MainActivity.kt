package com.manualaudiotoggle

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

enum class AudioLabel(val label: String, val subtitle: String, val accent: Color) {
    EFFECTS_ACTIVE(
        "Effects Active",
        "ro.audio.ignore_effects = false (EQ, Dolby, ViPER enabled)",
        Color(0xFF4ADE80)
    ),
    RAW_BYPASS(
        "Raw Bypass",
        "ro.audio.ignore_effects = true (system audio effects bypassed)",
        Color(0xFFFBBF24)
    ),
    STOCK_DEFAULT(
        "Stock Default",
        "Property override deleted (true stock Android behavior)",
        Color(0xFF93C5FD)
    )
}

private val AppDarkColors = darkColorScheme(
    primary = Color(0xFF60A5FA),
    secondary = Color(0xFF4ADE80),
    background = Color(0xFF0F1115),
    surface = Color(0xFF171A21),
    surfaceVariant = Color(0xFF222733),
    error = Color(0xFFF87171)
)

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme(colorScheme = AppDarkColors) {
                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = MaterialTheme.colorScheme.background
                ) {
                    ManualAudioApp(MatRepository.getInstance(this@MainActivity))
                }
            }
        }
    }
}

@Composable
private fun ManualAudioApp(repo: MatRepository) {
    var selectedTab by remember { mutableStateOf(0) }
    var diag by remember { mutableStateOf(DiagnosticsData()) }
    var logs by remember { mutableStateOf<List<String>>(emptyList()) }
    var isBusy by remember { mutableStateOf(true) }
    var statusMessage by remember { mutableStateOf<String?>(null) }
    var statusIsError by remember { mutableStateOf(false) }

    fun refreshAll() {
        isBusy = true
        repo.loadDiagnostics { d ->
            diag = d
            isBusy = false
            repo.fetchLogs { l -> logs = l }
        }
    }

    LaunchedEffect(Unit) {
        refreshAll()
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.safeDrawing)
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Column {
                Text(
                    "Manual Audio Toggle",
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.SemiBold
                )
                Text(
                    "ro.audio.ignore_effects • Rust Root Daemon",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
            val dotColor = when {
                !diag.connected -> Color(0xFFF87171)
                diag.daemonUid == 0 -> Color(0xFF4ADE80)
                else -> Color(0xFFFBBF24)
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(
                    modifier = Modifier
                        .size(10.dp)
                        .clip(CircleShape)
                        .background(dotColor)
                )
                Spacer(Modifier.width(6.dp))
                Text(
                    when {
                        isBusy && !diag.connected -> "Connecting"
                        !diag.connected -> "Offline"
                        diag.daemonUid == 0 -> "UID 0"
                        else -> "UID ${diag.daemonUid}"
                    },
                    fontSize = 12.sp,
                    color = dotColor
                )
            }
        }

        TabRow(selectedTabIndex = selectedTab) {
            Tab(selected = selectedTab == 0, onClick = { selectedTab = 0 }, text = { Text("Dashboard") })
            Tab(selected = selectedTab == 1, onClick = { selectedTab = 1; repo.fetchLogs { logs = it } }, text = { Text("Diagnostics") })
            Tab(selected = selectedTab == 2, onClick = { selectedTab = 2 }, text = { Text("Settings") })
        }

        when (selectedTab) {
            0 -> DashboardTab(
                diag = diag,
                isBusy = isBusy,
                statusMessage = statusMessage,
                statusIsError = statusIsError,
                onRefresh = { refreshAll() },
                onSelectState = { label ->
                    isBusy = true
                    statusMessage = "Applying $label & restarting audioserver..."
                    statusIsError = false
                    repo.setState(label, restart = true) { result, updated ->
                        diag = updated
                        isBusy = false
                        statusMessage = result.message
                        statusIsError = !result.ok
                        repo.fetchLogs { logs = it }
                    }
                },
                onRecover = {
                    isBusy = true
                    statusMessage = "Recovering Stock Default..."
                    statusIsError = false
                    repo.recoverStock { result, updated ->
                        diag = updated
                        isBusy = false
                        statusMessage = result.message
                        statusIsError = !result.ok
                        repo.fetchLogs { logs = it }
                    }
                },
                modifier = Modifier.weight(1f)
            )
            1 -> DiagnosticsTab(
                diag = diag,
                logs = logs,
                isBusy = isBusy,
                onRefresh = { refreshAll() },
                modifier = Modifier.weight(1f)
            )
            2 -> SettingsTab(
                diag = diag,
                isBusy = isBusy,
                statusMessage = statusMessage,
                statusIsError = statusIsError,
                onRunMethod = { method, busyText ->
                    isBusy = true
                    statusMessage = busyText
                    statusIsError = false
                    repo.runSimpleAction(method) { result, updated ->
                        diag = updated
                        isBusy = false
                        statusMessage = result.message
                        statusIsError = !result.ok
                        repo.fetchLogs { logs = it }
                    }
                },
                modifier = Modifier.weight(1f)
            )
        }
    }
}

@Composable
private fun DashboardTab(
    diag: DiagnosticsData,
    isBusy: Boolean,
    statusMessage: String?,
    statusIsError: Boolean,
    onRefresh: () -> Unit,
    onSelectState: (String) -> Unit,
    onRecover: () -> Unit,
    modifier: Modifier = Modifier
) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        if (!diag.connected || diag.daemonUid != 0) {
            Card(
                colors = CardDefaults.cardColors(containerColor = Color(0xFF3A1A1D)),
                modifier = Modifier.fillMaxWidth()
            ) {
                Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        if (diag.rootDenied) "Root Access Required" else "Daemon Root Check",
                        fontWeight = FontWeight.SemiBold,
                        color = Color(0xFFFCA5A5)
                    )
                    Text(
                        diag.errorMessage ?: if (isBusy) "Binding RootService..." else "Waiting for root daemon",
                        fontSize = 12.sp,
                        color = Color(0xFFFECACA)
                    )
                    if (!isBusy) {
                        TextButton(onClick = onRefresh, contentPadding = PaddingValues(0.dp)) {
                            Text("Retry Connection", color = Color(0xFFFCA5A5))
                        }
                    }
                }
            }
        }

        if (diag.recoveryFlag) {
            Card(
                colors = CardDefaults.cardColors(containerColor = Color(0xFF3B2F14)),
                modifier = Modifier.fillMaxWidth()
            ) {
                Text(
                    "Recovery triggered: boot-hook or repeated restart failures reverted to Stock Default.",
                    modifier = Modifier.padding(12.dp),
                    fontSize = 12.sp,
                    color = Color(0xFFFDE68A)
                )
            }
        }

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text("Live State: ${diag.liveState}", fontWeight = FontWeight.SemiBold)
                    val syncColor = if (diag.inSync) Color(0xFF4ADE80) else Color(0xFFFBBF24)
                    Text(
                        if (!diag.connected) "Offline" else if (diag.inSync) "In Sync" else "Out of Sync",
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = syncColor
                    )
                }
                Text(
                    "Desired: ${diag.desiredState} • Raw prop: ${diag.rawProp ?: "<unset>"}",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                Text(
                    "audioserver PID: ${diag.audioserverPid ?: "?"} • Last latency: ${diag.lastLatencyMs} ms",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                if (diag.connected && !diag.inSync && !isBusy && diag.daemonUid == 0) {
                    TextButton(
                        onClick = { onSelectState(diag.desiredState) },
                        contentPadding = PaddingValues(0.dp)
                    ) {
                        Text("Sync Now (${diag.desiredState})")
                    }
                }
            }
        }

        if (isBusy) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }

        AudioLabel.entries.forEach { entry ->
            val selected = diag.connected && diag.liveState == entry.label
            val enabled = diag.connected && diag.daemonUid == 0 && !isBusy
            OutlinedCard(
                onClick = { if (enabled) onSelectState(entry.label) },
                enabled = enabled,
                modifier = Modifier.fillMaxWidth(),
                border = BorderStroke(
                    width = if (selected) 2.dp else 1.dp,
                    color = if (selected) entry.accent else MaterialTheme.colorScheme.surfaceVariant
                )
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(entry.label, fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
                        Spacer(Modifier.height(2.dp))
                        Text(
                            entry.subtitle,
                            fontSize = 12.sp,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                    if (selected) {
                        Spacer(Modifier.width(8.dp))
                        Text(
                            "ACTIVE",
                            fontSize = 11.sp,
                            fontWeight = FontWeight.Bold,
                            color = entry.accent
                        )
                    }
                }
            }
        }

        Button(
            onClick = onRecover,
            enabled = diag.connected && diag.daemonUid == 0 && !isBusy,
            colors = ButtonDefaults.buttonColors(containerColor = Color(0xFF7F1D1D)),
            modifier = Modifier.fillMaxWidth()
        ) {
            Text("One-Tap Stock Recovery", color = Color.White)
        }

        if (!statusMessage.isNullOrBlank()) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Text(
                    statusMessage,
                    modifier = Modifier.padding(12.dp),
                    fontSize = 12.sp,
                    color = if (statusIsError) Color(0xFFFCA5A5) else MaterialTheme.colorScheme.onSurface
                )
            }
        }

        OutlinedButton(
            onClick = onRefresh,
            enabled = !isBusy,
            modifier = Modifier.fillMaxWidth()
        ) {
            Text("Refresh Status")
        }
    }
}

@Composable
private fun DiagnosticsTab(
    diag: DiagnosticsData,
    logs: List<String>,
    isBusy: Boolean,
    onRefresh: () -> Unit,
    modifier: Modifier = Modifier
) {
    val clipboard = LocalClipboardManager.current
    var copiedNotice by remember { mutableStateOf(false) }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                DiagRow("Root Manager", diag.rootManager)
                DiagRow("resetprop Path", diag.resetpropPath)
                DiagRow("SELinux Mode", diag.selinuxMode)
                DiagRow(
                    "Daemon UID",
                    when {
                        diag.daemonUid == null -> "Offline"
                        diag.daemonUid == 0 -> "0 (root)"
                        else -> "${diag.daemonUid} (NOT ROOT!)"
                    },
                    valueColor = when (diag.daemonUid) {
                        0 -> Color(0xFF4ADE80)
                        null -> MaterialTheme.colorScheme.onSurfaceVariant
                        else -> Color(0xFFF87171)
                    }
                )
                DiagRow("Daemon PID", diag.daemonPid?.toString() ?: "-")
                DiagRow(
                    "audioserver",
                    if (diag.audioserverPid != null) {
                        "PID ${diag.audioserverPid} • up ${diag.audioserverUptimeSec ?: "?"}s"
                    } else {
                        "Not found"
                    }
                )
                DiagRow("Boot-Hook", diag.bootHookStatus)
                DiagRow("Desired / Live", "${diag.desiredState} / ${diag.liveState}")
                DiagRow("Recovery Flag", if (diag.recoveryFlag) "ACTIVE" else "Clear")
                DiagRow("Restart Failures", diag.consecutiveRestartFails.toString())
                DiagRow("Last Latency", "${diag.lastLatencyMs} ms")
                if (diag.bootHookIssues.isNotEmpty()) {
                    Text(
                        "Issues: ${diag.bootHookIssues.joinToString("; ")}",
                        fontSize = 11.sp,
                        color = Color(0xFFFBBF24)
                    )
                }
            }
        }

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(
                onClick = {
                    copiedNotice = false
                    onRefresh()
                },
                enabled = !isBusy
            ) {
                Text("Refresh")
            }
            OutlinedButton(onClick = {
                clipboard.setText(AnnotatedString(logs.joinToString("\n")))
                copiedNotice = true
            }) {
                Text(if (copiedNotice) "Copied" else "Copy Logs")
            }
        }

        Card(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f)
        ) {
            if (logs.isEmpty()) {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    Text("No daemon logs yet", fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            } else {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    items(logs) { line ->
                        Text(line, fontSize = 11.sp, fontFamily = FontFamily.Monospace)
                    }
                }
            }
        }
    }
}

@Composable
private fun DiagRow(label: String, value: String, valueColor: Color = Color.Unspecified) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween
    ) {
        Text(label, fontSize = 12.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Spacer(Modifier.width(12.dp))
        Text(
            value,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            color = if (valueColor == Color.Unspecified) MaterialTheme.colorScheme.onSurface else valueColor
        )
    }
}

@Composable
private fun SettingsTab(
    diag: DiagnosticsData,
    isBusy: Boolean,
    statusMessage: String?,
    statusIsError: Boolean,
    onRunMethod: (String, String) -> Unit,
    modifier: Modifier = Modifier
) {
    var confirmRemove by remember { mutableStateOf(false) }
    val ready = diag.connected && diag.daemonUid == 0 && !isBusy

    if (confirmRemove) {
        AlertDialog(
            onDismissRequest = { confirmRemove = false },
            title = { Text("Remove Boot-Hook?") },
            text = { Text("Deletes /data/adb/modules/manual_audio_toggle/ and resets boot_fails.") },
            confirmButton = {
                TextButton(onClick = {
                    confirmRemove = false
                    onRunMethod("remove_boot_hook", "Removing boot hook...")
                }) {
                    Text("Remove", color = Color(0xFFF87171))
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmRemove = false }) { Text("Cancel") }
            }
        )
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Boot-Hook Module (v4.0)", fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
                Text(
                    "Status: ${diag.bootHookStatus} • No system/ mount, no killall in post-fs-data.sh.",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(
                        onClick = { onRunMethod("install_boot_hook", "Installing boot hook...") },
                        enabled = ready,
                        modifier = Modifier.weight(1f)
                    ) { Text("Install / Update") }
                    OutlinedButton(
                        onClick = { onRunMethod("verify_boot_hook", "Verifying boot hook...") },
                        enabled = ready,
                        modifier = Modifier.weight(1f)
                    ) { Text("Verify") }
                }
                OutlinedButton(
                    onClick = { confirmRemove = true },
                    enabled = ready,
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("Remove Boot-Hook", color = if (ready) Color(0xFFF87171) else Color.Unspecified)
                }
            }
        }

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Legacy v3.0 Migration", fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
                Text(
                    "Imports bare true/false from /data/adb/modules/manual_audio_toggle/audio_state.prop into state.json + boot_state (will not overwrite an existing state.json).",
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                Button(
                    onClick = { onRunMethod("migrate_legacy", "Checking legacy v3.0 state...") },
                    enabled = ready,
                    modifier = Modifier.fillMaxWidth()
                ) { Text("Migrate Legacy v3.0") }
            }
        }

        if (!statusMessage.isNullOrBlank()) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Text(
                    statusMessage,
                    modifier = Modifier.padding(12.dp),
                    fontSize = 12.sp,
                    color = if (statusIsError) Color(0xFFFCA5A5) else MaterialTheme.colorScheme.onSurface
                )
            }
        }

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("About & Credits", fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
                Text("Original Magisk module: manual_audio_toggle v3.0 by @TimeToCookBro", fontSize = 12.sp)
                Text("App core: Hybrid libsu RootService + Rust arm64-v8a daemon (mat-core)", fontSize = 12.sp)
            }
        }
    }
}
