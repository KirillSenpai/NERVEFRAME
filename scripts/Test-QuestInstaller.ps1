# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
# Offline. No adb.exe is located or executed, even in the install cases.
param([Parameter(Mandatory)][string]$ApkPath)
$ErrorActionPreference = 'Stop'
$fileName = (Get-Item -LiteralPath $ApkPath).FullName
. (Join-Path $PSScriptRoot 'Install-NerveframeQuest.ps1')
function Resolve-QuestAdb([string]$Path) { 'mock-adb' }
function Invoke-QuestAdb([string]$Exe,[string[]]$Arguments) {
    if ($Exe -ne 'mock-adb') { throw 'Real ADB blocked' }
    $script:calls++
    if (($Arguments -join ' ') -eq 'devices -l') { return $script:devices }
    if ($Arguments[0] -cne '-s' -or $Arguments[1] -cne 'TEST') { throw 'Wrong device' }
    if ($Arguments[2] -eq 'install') {
        if ($Arguments.Count -ne 5 -or $Arguments[3] -cne '-r' -or $Arguments[4] -cne $script:fileName) { throw 'Unexpected install arguments' }
        $script:writes++
        if ($script:apply) { $script:installed = $script:code }
        return $script:response
    }
    switch ($Arguments[2..($Arguments.Count-1)] -join ' ') {
        'shell getprop ro.product.model' { return $script:model }
        'shell getprop ro.product.cpu.abilist' { return $script:abi }
        'shell pm list packages --show-versioncode org.openstreamxr.desktop' {
            if (!$script:installed) { return '' }
            return "package:org.openstreamxr.desktop versionCode:$script:installed"
        }
        default { throw 'Unexpected ADB command' }
    }
}
function Assert-QuestInstaller([bool]$Check) {
    if (!$Check) { throw "Installer test failed at $($MyInvocation.ScriptLineNumber)" }
    $script:checks++
}
function Expect-QuestFailure([scriptblock]$Block,[string]$Pattern) {
    try { $null = & $Block }
    catch {
        if ($_.Exception.Message -notmatch $Pattern) { throw }
        $script:checks++
        return
    }
    throw "Expected error matching $Pattern"
}
$checks = $calls = $writes = 0
$info = Invoke-NerveframeInstall -ApkPath $fileName -VerifyOnly
$code = [long]$info.VersionCode
Assert-QuestInstaller ($code -gt 0 -and $info.Package -ceq 'org.openstreamxr.desktop')
$settings = @{ ApkPath=$fileName }
Expect-QuestFailure { Invoke-NerveframeInstall @settings -ExpectedSha256 ('0' * 64) } 'SHA-256'
Assert-QuestInstaller ($calls -eq 0)
$devices = 'TEST unauthorized'
Expect-QuestFailure { Invoke-NerveframeInstall @settings } 'USB'
$devices = 'TEST offline'
Expect-QuestFailure { Invoke-NerveframeInstall @settings } 'offline'
$devices = "TEST device model:Quest_3S$([Environment]::NewLine)OTHER device"
Expect-QuestFailure { Invoke-NerveframeInstall @settings } 'DeviceSerial'
$settings.DeviceSerial = 'TEST'
$model = 'Phone'
Expect-QuestFailure { Invoke-NerveframeInstall @settings } 'Quest 3'
$model = 'Quest 3S'
$abi = 'x86_64'
Expect-QuestFailure { Invoke-NerveframeInstall @settings } 'arm64'
$abi = 'arm64-v8a,armeabi-v7a'
$installed = $code + 1
Expect-QuestFailure { Invoke-NerveframeInstall @settings } 'Понижение'
$installed = $code - 1
Invoke-NerveframeInstall @settings -WhatIf
Assert-QuestInstaller ($writes -eq 0)
$apply = $false
$response = 'Success'
Expect-QuestFailure { Invoke-NerveframeInstall @settings } 'не совпал'
$response = 'unknown'
Expect-QuestFailure { Invoke-NerveframeInstall @settings } 'подтверждения'
$response = 'Success'
$apply = $true
$writes = 0
$settings.ExpectedSha256 = $info.SHA256
foreach ($current in 0,($code - 1),$code) {
    $installed = $current
    $message = Invoke-NerveframeInstall @settings
    Assert-QuestInstaller ($installed -eq $code -and $message -like 'Установлена*')
}
Assert-QuestInstaller ($writes -eq 3)
Write-Output "Quest installer. $checks checks passed offline."
