package com.manualaudiotoggle;

interface IMatRootInterface {
    String sendRpcRequest(String jsonRequest);
    boolean isDaemonAlive();
}
