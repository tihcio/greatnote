# Copia accanto a un motore (llama.cpp, whisper.cpp) le DLL del runtime
# Visual C++ di cui ha bisogno (vcruntime140, msvcp140, vcomp140...). Windows
# non le include: senza, su un computer dove nessun altro programma le ha
# installate, il motore non parte («VCRUNTIME140.dll non è stato trovato»).
#
# Le DLL vengono dalla cartella ridistribuibile di Visual Studio o dei Build
# Tools, già necessari per compilare l'app. Lo chiamano fetch-llama.ps1 e
# fetch-whisper.ps1.
param(
    [Parameter(Mandatory = $true)][string]$Target,
    # Cartella con le DLL, al posto di quella di Visual Studio.
    [string]$RuntimeDir = ""
)

$ErrorActionPreference = "Stop"

function Get-RuntimeFolders {
    if ($RuntimeDir) { return @($RuntimeDir) }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    if (-not (Test-Path $vswhere)) {
        throw "Visual Studio Build Tools non trovati: servono le DLL ridistribuibili di Visual C++."
    }
    $redist = @(& $vswhere -products * -prerelease -property installationPath) |
        ForEach-Object { Join-Path $_ "VC\Redist\MSVC" } |
        Where-Object { Test-Path $_ } |
        ForEach-Object { Get-ChildItem $_ -Directory } |
        Where-Object { $_.Name -match '^\d+(\.\d+)+$' -and (Test-Path (Join-Path $_.FullName "x64")) } |
        Sort-Object { [version]$_.Name } -Descending
    foreach ($version in $redist) {
        # Microsoft.VC143.CRT, Microsoft.VC143.OpenMP e simili, tutte della
        # stessa versione.
        $folders = @(Get-ChildItem (Join-Path $version.FullName "x64") -Directory |
            Where-Object { $_.Name -match '\.(CRT|OpenMP)$' })
        if ($folders | Where-Object { Test-Path (Join-Path $_.FullName "vcruntime140.dll") }) {
            return @($folders | ForEach-Object { $_.FullName })
        }
    }
    throw "DLL ridistribuibili di Visual C++ (x64) non trovate in Visual Studio."
}

# DLL del runtime nominate nei file della cartella.
function Get-RuntimeNames {
    $latin1 = [Text.Encoding]::GetEncoding(28591)
    $names = @{}
    Get-ChildItem $Target -File | Where-Object { $_.Extension -in ".exe", ".dll" } | ForEach-Object {
        $text = $latin1.GetString([IO.File]::ReadAllBytes($_.FullName))
        foreach ($match in [regex]::Matches($text, '(?i)\b(vcruntime|msvcp|vcomp|concrt)140(_[a-z0-9_]+)?\.dll')) {
            $names[$match.Value.ToLowerInvariant()] = $true
        }
    }
    return @($names.Keys | Sort-Object)
}

$folders = $null
# Si ripete finché non manca nulla: anche le DLL copiate ne usano altre.
while ($missing = @(Get-RuntimeNames | Where-Object { -not (Test-Path (Join-Path $Target $_)) })) {
    if (-not $folders) { $folders = @(Get-RuntimeFolders) }
    foreach ($name in $missing) {
        $source = $folders | ForEach-Object { Join-Path $_ $name } |
            Where-Object { Test-Path $_ } | Select-Object -First 1
        if (-not $source) { throw "$name non trovata in: $($folders -join ', ')" }
        $signature = Get-AuthenticodeSignature $source
        if ($signature.Status -ne "Valid" -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
            throw "$source non ha una firma Microsoft valida."
        }
        Copy-Item $source (Join-Path $Target $name)
        Write-Host "Runtime Visual C++: $name $((Get-Item $source).VersionInfo.ProductVersion)"
    }
}
Write-Host "Runtime Visual C++ completo in ${Target}: $((Get-RuntimeNames) -join ', ')"
