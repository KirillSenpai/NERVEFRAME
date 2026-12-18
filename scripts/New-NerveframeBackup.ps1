# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
[CmdletBinding()]
param(
    [string]$Repository = (Get-Location).Path,
    [string]$BackupRoot = (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'NERVEFRAME/backups')
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# Give each git process its own environment. The caller's index, object store,
# hooks, refs and shell environment must remain untouched, including on failure.
function Invoke-BackupGit([string]$At, [string[]]$Arguments, [hashtable]$Variables = @{}) {
    $psi = [Diagnostics.ProcessStartInfo]::new('git')
    $psi.WorkingDirectory = $At
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [Text.Encoding]::UTF8
    foreach ($name in @('GIT_DIR','GIT_COMMON_DIR','GIT_WORK_TREE','GIT_INDEX_FILE',
                         'GIT_OBJECT_DIRECTORY','GIT_ALTERNATE_OBJECT_DIRECTORIES','GIT_NAMESPACE')) {
        $null = $psi.Environment.Remove($name)
    }
    $psi.Environment['GIT_OPTIONAL_LOCKS'] = '0'
    $psi.Environment['GIT_TERMINAL_PROMPT'] = '0'
    foreach ($name in $Variables.Keys) { $psi.Environment[$name] = $Variables[$name] }
    foreach ($arg in @('-c','core.splitIndex=false','-c','core.fsmonitor=false',
                       '-c',"core.hooksPath=$hooks",'-c','core.longpaths=true') + $Arguments) {
        $psi.ArgumentList.Add($arg)
    }
    $process = [Diagnostics.Process]::Start($psi)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $process.WaitForExit()
        if ($process.ExitCode) { throw "Git $($Arguments[0]) failed. $($stderr.Result.Trim())" }
        return $stdout.Result.TrimEnd([char[]]"`r`n")
    } finally { $process.Dispose() }
}

function Assert-BackupTrees([string]$Store) {
    # Block unsafe paths even if a key was force-added or later removed.
    $denyPath = '(?i)(^|/)(\.local|\.media-setup-[^/]+|artifacts|target|media|__pycache__)(/|$)' +
                '|(^|/)(\.env(\.[^/]+)?|local\.properties|id_(rsa|ed25519)|credentials(\.json)?|toolchain\.json)$' +
                '|\.(pfx|p12|apk|idsig|key|pem|jks|keystore|dpapi|bundle|log|dmp)$'
    $paths = Invoke-BackupGit $Store @('log','-m','--root','--name-only','--format=','-z','worktree')
    foreach ($path in $paths.Split([char]0)) {
        if ($path -match $denyPath) { throw 'Blocked private or generated path in backup history. Review locally.' }
    }
    $pattern = '-----BEGIN (RSA |OPENSSH |EC |DSA |ENCRYPTED )?PRIVATE KEY-----|github_pat_[[:alnum:]_]{30,}|gh[pours]_[[:alnum:]]{30,}'
    if (Invoke-BackupGit $Store @('log','-m','--root','--format=%H','-1',"-G$pattern",'worktree')) {
        throw 'Possible secret in backup history. Review locally.'
    }
}

$id = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ') + '-' + [Guid]::NewGuid().ToString('N').Substring(0,8)
$root = [IO.Path]::GetFullPath($BackupRoot, (Get-Location).Path)
$stage = Join-Path $root ".tmp-$id"
$hooks = Join-Path $stage 'no-hooks'
$source = Invoke-BackupGit (Get-Item -LiteralPath $Repository).FullName @('rev-parse','--show-toplevel')
$locations = Invoke-BackupGit $source @('worktree','list','--porcelain','-z')
foreach ($field in $locations.Split([char]0)) {
    if (!$field.StartsWith('worktree ')) { continue }
    $relative = [IO.Path]::GetRelativePath($field.Substring(9), $root)
    if (![IO.Path]::IsPathRooted($relative) -and $relative -notmatch '^\.\.([\\/]|$)') {
        throw 'BackupRoot must be outside all worktrees.'
    }
}
for ($dir = [IO.DirectoryInfo]::new($root); $dir; $dir = $dir.Parent) {
    if ($dir.Exists -and ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'BackupRoot must not traverse symlinks or junctions.'
    }
}
try { $head = Invoke-BackupGit $source @('rev-parse','--verify','HEAD') }
catch { throw 'No readable HEAD. Create the first commit before backing up.' }
if ((Invoke-BackupGit $source @('rev-parse','--is-shallow-repository')) -ne 'false') {
    throw 'A complete backup requires a full history.'
}
$index = Invoke-BackupGit $source @('rev-parse','--path-format=absolute','--git-path','index')
$objects = Invoke-BackupGit $source @('rev-parse','--path-format=absolute','--git-path','objects')
$format = Invoke-BackupGit $source @('rev-parse','--show-object-format')
$untracked = Invoke-BackupGit $source @('ls-files','--others','--exclude-standard','-z')
$count = $untracked.Split([char]0,[StringSplitOptions]::RemoveEmptyEntries).Length
if ($count) { Write-Warning "$count untracked files excluded. Review and explicitly stage files needed in a backup." }
if ((Invoke-BackupGit $source @('ls-files','-v','-z')) -match '(^|\x00)S ') {
    throw 'Sparse checkouts and skip-worktree entries are unsupported.'
}

$null = New-Item -ItemType Directory -Path $stage
try {
    $store = Join-Path $stage 'store'
    $outputDir = Join-Path $stage 'output'
    $restore = Join-Path $stage 'restore'
    $null = New-Item -ItemType Directory -Path $outputDir
    $null = Invoke-BackupGit $stage @('init','--bare','--quiet',"--object-format=$format",$store)
    Set-Content -LiteralPath (Join-Path $store 'objects/info/alternates') -Value "$objects`n" -NoNewline -Encoding utf8NoBOM
    $copy = Join-Path $stage 'index'
    [IO.File]::Copy($index, $copy)
    $indexHash = (Get-FileHash -LiteralPath $copy).Hash
    $vars = @{ GIT_INDEX_FILE=$copy; GIT_OBJECT_DIRECTORY=(Join-Path $store 'objects') }
    $indexTree = Invoke-BackupGit $source @('write-tree') $vars
    if ((Invoke-BackupGit $store @('ls-tree','-r','-z',$indexTree)) -match '(^|\x00)160000 ') {
        throw 'Submodule contents require a separate backup.'
    }
    # Rebuild from the staged tree to ignore intent-to-add and stale stat hints.
    $vars.GIT_INDEX_FILE = Join-Path $stage 'working-index'
    $null = Invoke-BackupGit $source @('read-tree',$indexTree) $vars
    $null = Invoke-BackupGit $source @('add','-u','--','.') $vars
    $worktreeTree = Invoke-BackupGit $source @('write-tree') $vars
    $identity = @{ GIT_AUTHOR_NAME='NERVEFRAME'; GIT_COMMITTER_NAME='NERVEFRAME'
                   GIT_AUTHOR_EMAIL='backup@example.invalid'; GIT_COMMITTER_EMAIL='backup@example.invalid' }
    $staged = Invoke-BackupGit $store @('commit-tree',$indexTree,'-p',$head,'-m','Staged snapshot') $identity
    $working = Invoke-BackupGit $store @('commit-tree',$worktreeTree,'-p',$staged,'-m','Working snapshot') $identity
    $refs = @{ base=$head; staged=$staged; worktree=$working }
    foreach ($name in $refs.Keys) {
        $null = Invoke-BackupGit $store @('update-ref',"refs/heads/$name",$refs[$name])
    }
    Assert-BackupTrees $store
    $bundle = Join-Path $outputDir 'source.bundle'
    $null = Invoke-BackupGit $store @('bundle','create',$bundle,'refs/heads/base','refs/heads/staged','refs/heads/worktree')
    $sha = (Get-FileHash -Algorithm SHA256 -LiteralPath $bundle).Hash.ToLowerInvariant()

    # Start with an empty object store. No source refs or alternates can hide
    # a missing prerequisite during verification or reconstruction.
    $null = Invoke-BackupGit $stage @('init','--quiet',"--object-format=$format",$restore)
    $null = Invoke-BackupGit $restore @('bundle','verify',$bundle)
    $null = Invoke-BackupGit $restore @('fetch','--quiet',$bundle,'refs/heads/*:refs/remotes/backup/*')
    $null = Invoke-BackupGit $restore @('fsck','--full','--no-dangling')
    foreach ($name in $refs.Keys) {
        if ((Invoke-BackupGit $restore @('rev-parse',"refs/remotes/backup/$name")) -cne $refs[$name]) {
            throw 'Restored commit differs from snapshot.'
        }
    }
    $null = Invoke-BackupGit $restore @('read-tree',$working)
    $null = Invoke-BackupGit $restore @('checkout-index','--all')
    $null = Invoke-BackupGit $restore @('diff','--quiet','--')
    if ((Invoke-BackupGit $restore @('write-tree')) -cne $worktreeTree) { throw 'Restored tree differs from snapshot.' }
    if ((Get-FileHash -LiteralPath $index).Hash -cne $indexHash -or
        (Invoke-BackupGit $source @('rev-parse','HEAD')) -cne $head) {
        throw 'Source HEAD or index changed. Pause writers and retry.'
    }
    $null = Invoke-BackupGit $source @('diff','--quiet','--') $vars
    $record = [ordered]@{
        Id=$id; Verified=$true; Sha256=$sha; Head=$head; IndexTree=$indexTree
        WorktreeTree=$worktreeTree; UntrackedCount=$count
    }
    $record | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $outputDir 'manifest.json') -Encoding utf8NoBOM
    Set-Content -LiteralPath "$bundle.sha256" -Value "$sha  source.bundle" -Encoding ascii
    $final = Join-Path $root $id
    if ((Split-Path -Parent $outputDir) -ne $stage -or (Test-Path -LiteralPath $final)) { throw 'Unexpected backup path.' }
    Move-Item -LiteralPath $outputDir -Destination $final
    $record.Directory = $final
    $record.Bundle = Join-Path $final 'source.bundle'
    [pscustomobject]$record
} finally {
    $resolved = (Get-Item -LiteralPath $stage -Force).FullName
    if ($resolved -ne (Join-Path $root ".tmp-$id")) { throw 'Unexpected backup staging path.' }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
