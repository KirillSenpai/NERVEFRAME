# SPDX-License-Identifier: MIT OR Apache-2.0
#requires -Version 7.0
# Offline, all repository operations run inside a fresh temporary directory.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
foreach ($name in 'GIT_DIR','GIT_COMMON_DIR','GIT_WORK_TREE','GIT_INDEX_FILE','GIT_OBJECT_DIRECTORY') {
    if ([Environment]::GetEnvironmentVariable($name)) { throw "Unset $name for this isolated test." }
}
$checks = 0
function Assert-BackupTest([bool]$Check) {
    if (!$Check) { throw "Backup check failed at $($MyInvocation.ScriptLineNumber)" }
    $script:checks++
}
function Expect-BackupError([scriptblock]$Block, [string]$Pattern) {
    try { $null = & $Block }
    catch {
        if ($_.Exception.Message -notmatch $Pattern) { throw }
        $script:checks++
        return
    }
    throw "Expected error matching $Pattern"
}
function Invoke-FixtureGit([string]$In, [string[]]$Arguments) {
    $out = & git -C $In -c "core.hooksPath=$scratch/no-hooks" -c user.name=Fixture -c user.email=fixture@example.invalid -c commit.gpgSign=false @Arguments
    if ($LASTEXITCODE) { throw "Git fixture failure at $($MyInvocation.ScriptLineNumber)" }
    return $out
}
$backup = Join-Path $PSScriptRoot 'New-NerveframeBackup.ps1'
$tmp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$leaf = "nf backup $([Guid]::NewGuid().ToString('N'))"
$scratch = Join-Path $tmp $leaf
$null = New-Item -ItemType Directory -Path $scratch
try {
    $repo = Join-Path $scratch 'исходники'
    $dest = Join-Path $scratch 'копии'
    $options = @{ Repository=$repo; BackupRoot=$dest; WarningAction='SilentlyContinue' }
    Invoke-FixtureGit $scratch @('init','-q','-b','test',$repo)
    Expect-BackupError { & $backup @options } 'first commit'
    Invoke-FixtureGit $repo @('config','core.autocrlf','false')
    Set-Content -LiteralPath (Join-Path $repo '.gitignore') -Value '.local/','*.key'
    foreach ($name in 'edit.txt','one file','two') { Set-Content -LiteralPath (Join-Path $repo $name) -Value 'base' }
    Invoke-FixtureGit $repo @('add','--','.')
    Invoke-FixtureGit $repo @('commit','-qm','Initial')
    $head = Invoke-FixtureGit $repo @('rev-parse','HEAD')
    $clean = & $backup @options
    Assert-BackupTest ($clean.Verified -and ($clean.IndexTree -eq $clean.WorktreeTree))
    Assert-BackupTest ($clean.Head -eq $head -and $clean.UntrackedCount -eq 0)
    Expect-BackupError { & $backup -Repository $repo -BackupRoot (Join-Path $repo 'inside') } 'outside'
    $edit = Join-Path $repo 'edit.txt'
    $private = Join-Path $repo 'private.key'
    Set-Content -LiteralPath $private -Value 'excluded fixture'
    Set-Content -LiteralPath $edit -Value 'stage'
    Set-Content -LiteralPath (Join-Path $repo 'added.txt') -Value 'new'
    Set-Content -LiteralPath (Join-Path $repo 'omitted.txt') -Value 'untracked'
    Invoke-FixtureGit $repo @('rm','-q','--','one file')
    Invoke-FixtureGit $repo @('add','--','edit.txt','added.txt')
    Set-Content -LiteralPath $edit -Value 'work'
    Remove-Item -LiteralPath (Join-Path $repo 'two')
    $index = Join-Path $repo '.git/index'
    $oldHash = (Get-FileHash -LiteralPath $index).Hash
    $oldRefs = Invoke-FixtureGit $repo @('show-ref')
    $oldObjects = @(Get-ChildItem -LiteralPath (Join-Path $repo '.git/objects') -File -Recurse).Count
    $result = & $backup @options
    Assert-BackupTest ($result.Verified -and $result.Head -eq $head -and $result.UntrackedCount -eq 1)
    Assert-BackupTest ($result.Sha256 -eq (Get-FileHash -LiteralPath $result.Bundle).Hash)
    Assert-BackupTest ($result.IndexTree -ne $result.WorktreeTree)
    Assert-BackupTest ($oldHash -eq (Get-FileHash -LiteralPath $index).Hash)
    Assert-BackupTest ($oldRefs -eq (Invoke-FixtureGit $repo @('show-ref')))
    Assert-BackupTest ($oldObjects -eq @(Get-ChildItem -LiteralPath (Join-Path $repo '.git/objects') -File -Recurse).Count)
    Assert-BackupTest ((Get-Content -LiteralPath $edit) -eq 'work')
    $restored = Join-Path $scratch 'restored'
    Invoke-FixtureGit $scratch @('clone','-q','-b','worktree','--',$result.Bundle,$restored)
    Assert-BackupTest ((Get-Content -LiteralPath (Join-Path $restored 'edit.txt')) -eq 'work')
    Assert-BackupTest ((Invoke-FixtureGit $restored @('show','origin/staged:edit.txt')) -eq 'stage')
    Assert-BackupTest ((Invoke-FixtureGit $restored @('show','origin/base:edit.txt')) -eq 'base')
    Assert-BackupTest ((Invoke-FixtureGit $restored @('rev-parse','origin/staged^{tree}')) -eq $result.IndexTree)
    Assert-BackupTest ((Invoke-FixtureGit $restored @('rev-parse','HEAD^{tree}')) -eq $result.WorktreeTree)
    Assert-BackupTest (Test-Path -LiteralPath (Join-Path $restored 'added.txt'))
    foreach ($name in 'one file','two','private.key','omitted.txt') {
        Assert-BackupTest (!(Test-Path -LiteralPath (Join-Path $restored $name)))
    }
    # Reconstruct the two layers in this new clone only.
    Invoke-FixtureGit $restored @('switch','--quiet','-c','recovered','origin/base')
    Invoke-FixtureGit $restored @('restore','--worktree','--source=origin/worktree','--','.')
    Invoke-FixtureGit $restored @('read-tree','origin/staged')
    Assert-BackupTest ((Invoke-FixtureGit $restored @('write-tree')) -eq $result.IndexTree)
    Invoke-FixtureGit $restored @('add','-u','--','.')
    Assert-BackupTest ((Invoke-FixtureGit $restored @('write-tree')) -eq $result.WorktreeTree)
    $linked = Join-Path $scratch 'linked'
    Invoke-FixtureGit $repo @('worktree','add','-q','--detach',$linked,$head)
    Set-Content -LiteralPath (Join-Path $linked 'edit.txt') -Value 'worktree'
    Set-Content -LiteralPath (Join-Path $linked 'intent.txt') -Value 'exclude'
    Invoke-FixtureGit $linked @('add','-N','--','intent.txt')
    $copy = & $backup -Repository $linked -BackupRoot $dest
    Assert-BackupTest ($copy.Verified -and $copy.IndexTree -ne $copy.WorktreeTree)
    $files = Invoke-FixtureGit $linked @('bundle','list-heads',$copy.Bundle)
    Assert-BackupTest ($files.Count -eq 3)
    $clone = Join-Path $scratch 'review'
    Invoke-FixtureGit $scratch @('clone','-q','-b','worktree','--',$copy.Bundle,$clone)
    Assert-BackupTest (!(Test-Path -LiteralPath (Join-Path $clone 'intent.txt')))
    Assert-BackupTest ((Get-Content -LiteralPath (Join-Path $clone 'edit.txt')) -eq 'worktree')
    Expect-BackupError { & $backup -Repository $linked -BackupRoot $repo } 'outside'
    $null = New-Item -ItemType Directory -Path (Join-Path $linked '.local')
    Set-Content -LiteralPath (Join-Path $linked '.local/private.json') -Value 'ignored'
    Invoke-FixtureGit $linked @('add','-f','--','.local/private.json')
    Expect-BackupError { & $backup -Repository $linked -BackupRoot $dest } 'Blocked private'
    Set-Content -LiteralPath $edit -Value ('-----BEGIN ' + 'PRIVATE KEY-----')
    Expect-BackupError { & $backup @options } 'secret'
    Set-Content -LiteralPath $edit -Value 'work'
    Invoke-FixtureGit $repo @('add','-f','--','private.key')
    Expect-BackupError { & $backup @options } 'Blocked private'
    Invoke-FixtureGit $repo @('commit','-qm','Private test file')
    Invoke-FixtureGit $repo @('rm','-q','--','private.key')
    Invoke-FixtureGit $repo @('commit','-qm','Remove private test file')
    Expect-BackupError { & $backup @options } 'Blocked private'
    Assert-BackupTest (@(Get-ChildItem -LiteralPath $dest -Force).Count -eq 3)
    "Backup checks passed: $checks"
} finally {
    $resolved = (Get-Item -LiteralPath $scratch -Force).FullName
    if ($resolved -ne (Join-Path $tmp $leaf)) { throw 'Unexpected test staging path.' }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
