<#
.SYNOPSIS
    Strictly read-only PE32+ verification audit for KeyGuard release binaries.
.DESCRIPTION
    Inspects keyguard.exe bytes without executing it, verifying:
    - PE32+ (x64) header and IMAGE_SUBSYSTEM_WINDOWS_GUI (2)
    - Embedded Win32 resources: RT_ICON (3), RT_GROUP_ICON (14), RT_VERSION (16), RT_MANIFEST (24)
    - Embedded manifest contains requireAdministrator and PerMonitorV2
    - Optional static CRT check (-RequireStaticCrt) ensuring no VCRUNTIME140/MSVCP140 DLL imports
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Path,

    [switch]$RequireStaticCrt
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Fail([string]$Message) {
    [Console]::Error.WriteLine("PE verification failed: $Message")
    exit 1
}

function Read-UInt16LE([byte[]]$Buf, [int]$Offset) {
    if ($Offset -lt 0 -or ($Offset + 2) -gt $Buf.Length) {
        Fail "Unexpected EOF reading UInt16 at offset $Offset"
    }
    return [System.BitConverter]::ToUInt16($Buf, $Offset)
}

function Read-UInt32LE([byte[]]$Buf, [int]$Offset) {
    if ($Offset -lt 0 -or ($Offset + 4) -gt $Buf.Length) {
        Fail "Unexpected EOF reading UInt32 at offset $Offset"
    }
    return [System.BitConverter]::ToUInt32($Buf, $Offset)
}

function Read-AsciiZ([byte[]]$Buf, [int]$Offset) {
    if ($Offset -lt 0 -or $Offset -ge $Buf.Length) {
        Fail "Unexpected EOF reading ASCII string at offset $Offset"
    }
    $end = $Offset
    while ($end -lt $Buf.Length -and $Buf[$end] -ne 0) {
        $end++
    }
    return [System.Text.Encoding]::ASCII.GetString($Buf, $Offset, $end - $Offset)
}

if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
    Fail "File not found: $Path"
}

$resolvedPath = (Resolve-Path -LiteralPath $Path).Path
$bytes = [System.IO.File]::ReadAllBytes($resolvedPath)
if ($bytes.Length -lt 256) {
    Fail "Binary too small ($($bytes.Length) bytes): $resolvedPath"
}

# 1. DOS + PE signature
if ($bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
    Fail "Missing DOS 'MZ' header"
}

$peOffset = [int](Read-UInt32LE $bytes 0x3C)
if ($peOffset -lt 0 -or ($peOffset + 24) -gt $bytes.Length) {
    Fail "Invalid e_lfanew offset: $peOffset"
}
if ($bytes[$peOffset] -ne 0x50 -or $bytes[$peOffset + 1] -ne 0x45 -or $bytes[$peOffset + 2] -ne 0 -or $bytes[$peOffset + 3] -ne 0) {
    Fail "Missing 'PE\0\0' signature at offset $peOffset"
}

# 2. COFF File Header + Optional Header (PE32+)
$coffOffset = $peOffset + 4
$machine = Read-UInt16LE $bytes ($coffOffset + 0)
$numSections = Read-UInt16LE $bytes ($coffOffset + 2)
$sizeOfOptHeader = Read-UInt16LE $bytes ($coffOffset + 16)

if ($machine -ne 0x8664) {
    Fail ("Expected AMD64 machine (0x8664), found 0x{0:X4}" -f $machine)
}

$optOffset = $coffOffset + 20
$magic = Read-UInt16LE $bytes ($optOffset + 0)
if ($magic -ne 0x20B) {
    Fail ("Expected PE32+ magic (0x020B), found 0x{0:X4}" -f $magic)
}

$subsystem = Read-UInt16LE $bytes ($optOffset + 68)
if ($subsystem -ne 2) {
    Fail "Expected IMAGE_SUBSYSTEM_WINDOWS_GUI (2), found subsystem $subsystem"
}

$numDataDirs = Read-UInt32LE $bytes ($optOffset + 108)
if ($numDataDirs -lt 3) {
    Fail "PE has fewer than 3 data directories ($numDataDirs)"
}

$importRva = Read-UInt32LE $bytes ($optOffset + 112 + 8)
$importSize = Read-UInt32LE $bytes ($optOffset + 112 + 12)
$rsrcRva = Read-UInt32LE $bytes ($optOffset + 112 + 16)
$rsrcSize = Read-UInt32LE $bytes ($optOffset + 112 + 20)

if ($rsrcRva -eq 0 -or $rsrcSize -eq 0) {
    Fail "Binary has no PE Resource (.rsrc) directory"
}

# 3. Section table + RVA resolver
$secTableOffset = $optOffset + $sizeOfOptHeader
$sections = @()
for ($i = 0; $i -lt $numSections; $i++) {
    $secOff = $secTableOffset + ($i * 40)
    $sections += [PSCustomObject]@{
        VirtualSize      = Read-UInt32LE $bytes ($secOff + 8)
        VirtualAddress   = Read-UInt32LE $bytes ($secOff + 12)
        SizeOfRawData    = Read-UInt32LE $bytes ($secOff + 16)
        PointerToRawData = Read-UInt32LE $bytes ($secOff + 20)
    }
}

function Convert-RvaToOffset([uint32]$Rva) {
    foreach ($sec in $sections) {
        if ($sec.SizeOfRawData -eq 0) { continue }
        $start = [uint64]$sec.VirtualAddress
        $end = $start + [uint64]$sec.SizeOfRawData
        if ([uint64]$Rva -ge $start -and [uint64]$Rva -lt $end) {
            return [int]($sec.PointerToRawData + ($Rva - $sec.VirtualAddress))
        }
    }
    return -1
}

# 4. Parse Resource Directory root & locate RT_ICON (3), RT_GROUP_ICON (14), RT_VERSION (16), RT_MANIFEST (24)
$rsrcBase = Convert-RvaToOffset $rsrcRva
if ($rsrcBase -lt 0) {
    Fail ("Unable to resolve Resource Directory RVA 0x{0:X8}" -f $rsrcRva)
}

function Get-ResourceDirectoryEntries([int]$DirOffset) {
    $namedCount = Read-UInt16LE $bytes ($DirOffset + 12)
    $idCount = Read-UInt16LE $bytes ($DirOffset + 14)
    $total = $namedCount + $idCount
    $entries = @()
    for ($i = 0; $i -lt $total; $i++) {
        $entryOff = $DirOffset + 16 + ($i * 8)
        $nameOrId = Read-UInt32LE $bytes ($entryOff + 0)
        $offsetToData = Read-UInt32LE $bytes ($entryOff + 4)
        $entries += [PSCustomObject]@{
            IsNamed      = (($nameOrId -band 0x80000000) -ne 0)
            Id           = ($nameOrId -band 0x7FFFFFFF)
            IsSubdir     = (($offsetToData -band 0x80000000) -ne 0)
            RelOffset    = [int]($offsetToData -band 0x7FFFFFFF)
        }
    }
    return ,$entries
}

function Get-FirstResourceLeafData([int]$DirOffset) {
    $entries = Get-ResourceDirectoryEntries $DirOffset
    foreach ($entry in $entries) {
        if ($entry.IsSubdir) {
            $leaf = Get-FirstResourceLeafData ($rsrcBase + $entry.RelOffset)
            if ($null -ne $leaf) {
                return $leaf
            }
        } else {
            $dataEntryOff = $rsrcBase + $entry.RelOffset
            $dataRva = Read-UInt32LE $bytes ($dataEntryOff + 0)
            $dataSize = [int](Read-UInt32LE $bytes ($dataEntryOff + 4))
            $dataFileOff = Convert-RvaToOffset $dataRva
            if ($dataFileOff -lt 0 -or ($dataFileOff + $dataSize) -gt $bytes.Length) {
                Fail ("Resource data entry RVA 0x{0:X8} (size $dataSize) is out of bounds" -f $dataRva)
            }
            $slice = New-Object byte[] $dataSize
            [System.Array]::Copy($bytes, $dataFileOff, $slice, 0, $dataSize)
            return ,$slice
        }
    }
    return $null
}

$rootEntries = Get-ResourceDirectoryEntries $rsrcBase
$rootIds = @($rootEntries | Where-Object { -not $_.IsNamed } | ForEach-Object { [int]$_.Id })

$requiredResourceTypes = [ordered]@{
    3  = 'RT_ICON'
    14 = 'RT_GROUP_ICON'
    16 = 'RT_VERSION'
    24 = 'RT_MANIFEST'
}

foreach ($typeId in $requiredResourceTypes.Keys) {
    if ($rootIds -notcontains $typeId) {
        Fail "Missing required Win32 resource $($requiredResourceTypes[$typeId]) (ID $typeId). Found IDs: $($rootIds -join ', ')"
    }
}

# 5. Inspect embedded RT_MANIFEST XML
$manifestRoot = $rootEntries | Where-Object { (-not $_.IsNamed) -and $_.Id -eq 24 } | Select-Object -First 1
if (-not $manifestRoot.IsSubdir) {
    Fail "RT_MANIFEST root entry is not a directory"
}

$manifestBytes = Get-FirstResourceLeafData ($rsrcBase + $manifestRoot.RelOffset)
if ($null -eq $manifestBytes -or $manifestBytes.Length -eq 0) {
    Fail "Unable to extract RT_MANIFEST payload"
}

$manifestText = [System.Text.Encoding]::UTF8.GetString($manifestBytes)
if ($manifestText.Contains("`0")) {
    $manifestText = [System.Text.Encoding]::Unicode.GetString($manifestBytes)
}

if ($manifestText -notmatch 'level\s*=\s*"requireAdministrator"') {
    Fail "Embedded RT_MANIFEST does not specify requireAdministrator"
}
if ($manifestText -notmatch 'PerMonitorV2') {
    Fail "Embedded RT_MANIFEST does not specify PerMonitorV2 DPI awareness"
}

# 6. Parse PE Import Table (and optionally enforce static CRT on MSVC CI builds)
$importedDlls = @()
if ($importRva -ne 0 -and $importSize -gt 0) {
    $impOff = Convert-RvaToOffset $importRva
    if ($impOff -lt 0) {
        Fail ("Unable to resolve Import Directory RVA 0x{0:X8}" -f $importRva)
    }

    $cursor = $impOff
    while (($cursor + 20) -le $bytes.Length) {
        $origFirstThunk = Read-UInt32LE $bytes ($cursor + 0)
        $timeDateStamp = Read-UInt32LE $bytes ($cursor + 4)
        $forwarderChain = Read-UInt32LE $bytes ($cursor + 8)
        $nameRva = Read-UInt32LE $bytes ($cursor + 12)
        $firstThunk = Read-UInt32LE $bytes ($cursor + 16)

        if ($origFirstThunk -eq 0 -and $timeDateStamp -eq 0 -and $forwarderChain -eq 0 -and $nameRva -eq 0 -and $firstThunk -eq 0) {
            break
        }

        if ($nameRva -ne 0) {
            $nameOff = Convert-RvaToOffset $nameRva
            if ($nameOff -ge 0) {
                $importedDlls += (Read-AsciiZ $bytes $nameOff)
            }
        }
        $cursor += 20
    }
}

if ($RequireStaticCrt) {
    $dynamicMsvcDlls = @($importedDlls | Where-Object { $_ -match '^(?i)(vcruntime|msvcp|concrt)\d*.*\.dll$' })
    if ($dynamicMsvcDlls.Count -gt 0) {
        Fail "Dynamic MSVC runtime DLLs imported despite -RequireStaticCrt: $($dynamicMsvcDlls -join ', ')"
    }
}

$sha256 = (Get-FileHash -LiteralPath $resolvedPath -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Output "PE verification PASSED: $resolvedPath"
Write-Output ("  Size:       {0:N0} bytes ({1:N2} MB)" -f $bytes.Length, ($bytes.Length / 1MB))
Write-Output "  SHA-256:    $sha256"
Write-Output "  Arch:       PE32+ (AMD64)"
Write-Output "  Subsystem:  IMAGE_SUBSYSTEM_WINDOWS_GUI (2)"
Write-Output "  Resources:  $($rootIds -join ', ') (RT_ICON, RT_GROUP_ICON, RT_VERSION, RT_MANIFEST present)"
Write-Output "  Manifest:   requireAdministrator + PerMonitorV2 verified ($($manifestBytes.Length) bytes)"
Write-Output "  Imports:    $($importedDlls.Count) DLL(s) ($($importedDlls -join ', '))"
if ($RequireStaticCrt) {
    Write-Output "  Static CRT: Verified (no VCRUNTIME/MSVCP dynamic DLL imports)"
}
