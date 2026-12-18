[CmdletBinding()]
param([string]$DeviceSerial)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$false
$projectRoot=Split-Path -Parent $PSScriptRoot
$config=Get-Content -LiteralPath (Join-Path $projectRoot '.local/toolchain.json') -Raw | ConvertFrom-Json
if(-not $DeviceSerial){$DeviceSerial=(Get-Content -LiteralPath (Join-Path $config.workRoot 'device-wifi.json') -Raw | ConvertFrom-Json).endpoint}
$buildRoot=Join-Path $config.workRoot 'build/codec-probe'
$classes=Join-Path $buildRoot 'classes'
New-Item -ItemType Directory -Path $classes -Force | Out-Null
$androidJar=Join-Path $config.androidSdkRoot 'platforms/android-34/android.jar'
& (Join-Path $config.javaHome 'bin/javac.exe') --release 8 -cp $androidJar -d $classes (Join-Path $projectRoot 'tools/codec-probe/CodecProbe.java')
if($LASTEXITCODE-ne0){throw 'Codec probe Java compilation failed.'}
$env:JAVA_HOME=$config.javaHome
$env:PATH=(Join-Path $config.javaHome 'bin')+';'+$env:PATH
$jar=Join-Path $buildRoot 'codec-probe.jar'
& (Join-Path $config.buildToolsDir 'd8.bat') --min-api 29 --lib $androidJar --output $jar (Join-Path $classes 'CodecProbe.class')
if($LASTEXITCODE-ne0){throw 'Codec probe DEX compilation failed.'}
& $config.adbExe -s $DeviceSerial push $jar /data/local/tmp/openstreamxr-codec-probe.jar | Out-Null
if($LASTEXITCODE-ne0){throw 'Cannot push the probe to the authorized Quest.'}
$lines=& $config.adbExe -s $DeviceSerial shell 'CLASSPATH=/data/local/tmp/openstreamxr-codec-probe.jar app_process /system/bin CodecProbe'
if($LASTEXITCODE-ne0){throw 'Codec probe failed on the device.'}
$json=@($lines | Where-Object {$_ -match '^\{.*\}$'}) | Select-Object -Last 1
if(-not $json){throw 'No codec inventory JSON returned.'}
$inventory=$json | ConvertFrom-Json
$inventory | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath (Join-Path $projectRoot '.local/quest-codecs.json') -Encoding utf8
$reportRoot=Join-Path $projectRoot ('artifacts/test-results/codecs-'+[DateTime]::UtcNow.ToString('yyyyMMddTHHmmssZ'))
New-Item -ItemType Directory -Path $reportRoot -Force | Out-Null
$inventory | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath (Join-Path $reportRoot 'capabilities.json') -Encoding utf8
$inventory.decoders | Where-Object hardwareAccelerated | Select-Object name,mime,lowLatencyFeature,targets | ConvertTo-Json -Depth 6
Write-Output "Full codec report: $reportRoot"
