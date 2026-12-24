param([ValidateSet('msvc','rust','python','jdk','android-tools','git')][string]$Component)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$configuredProxy = [System.Net.WebRequest]::DefaultWebProxy.GetProxy([Uri]'https://static.rust-lang.org')
if ($configuredProxy.Host -ne 'static.rust-lang.org' -and -not $env:HTTPS_PROXY) {
    $env:HTTPS_PROXY = $configuredProxy.AbsoluteUri
    $env:HTTP_PROXY = $configuredProxy.AbsoluteUri
}
$projectRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$toolRoot = Join-Path $projectRoot '.tools'
$downloadRoot = Join-Path $toolRoot 'downloads'
New-Item -ItemType Directory -Force -Path $downloadRoot | Out-Null

function Get-Asset([string]$Url, [string]$Destination) {
    if (-not (Test-Path -LiteralPath $Destination)) {
        Write-Output ('Downloading ' + [System.IO.Path]::GetFileName($Destination))
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Destination
    }
}

switch ($Component) {
    'msvc' {
        $installer = Join-Path $downloadRoot 'vs_buildtools.exe'
        Get-Asset 'https://aka.ms/vs/17/release/vs_BuildTools.exe' $installer
        $signature = Get-AuthenticodeSignature -LiteralPath $installer
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'Microsoft Corporation') { throw 'Invalid Microsoft installer signature' }
        $installDir = Join-Path $toolRoot 'vsbuildtools'
        $argsList = @('--quiet','--wait','--norestart','--nocache','--installPath', $installDir,'--add','Microsoft.VisualStudio.Workload.VCTools','--includeRecommended')
        $process = Start-Process -FilePath $installer -ArgumentList $argsList -WindowStyle Hidden -Wait -PassThru
        Write-Output ('MSVC installer exit: ' + $process.ExitCode)
        if ($process.ExitCode -notin @(0,3010)) { throw 'MSVC installation failed' }
    }
    'rust' { & rustup toolchain install 1.99.1 --profile minimal --component rustfmt --component clippy; if ($LASTEXITCODE -ne 0) { throw 'Rust installation failed' } }
    'python' { & uv venv (Join-Path $projectRoot '.venv') --python 3.11; if ($LASTEXITCODE -ne 0) { throw 'Python environment creation failed' } }
    'jdk' {
        $headers = @{ 'User-Agent' = 'MemoWeave-Development' }
        $release = Invoke-RestMethod -Uri 'https://api.github.com/repos/adoptium/temurin17-binaries/releases/latest' -Headers $headers
        $asset = $release.assets | Where-Object { $_.name -match '^OpenJDK17U-jdk_x64_windows_hotspot_.*\.zip$' } | Select-Object -First 1
        if (-not $asset) { throw 'Official JDK asset not found' }
        $zip = Join-Path $downloadRoot $asset.name
        Get-Asset $asset.browser_download_url $zip
        $checksumBody = (Invoke-WebRequest -UseBasicParsing -Uri ($asset.browser_download_url + '.sha256.txt')).Content
        if ($checksumBody -is [byte[]]) { $checksumBody = [System.Text.Encoding]::UTF8.GetString($checksumBody) }
        $checksum = $checksumBody.Trim().Split(' ')[0]
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $checksum) { throw 'JDK checksum mismatch' }
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $toolRoot 'jdk') -Force
        Write-Output ('JDK installed: ' + $release.tag_name)
    }
    'android-tools' {
        $zip = Join-Path $downloadRoot 'commandlinetools-win-15859902_latest.zip'
        Get-Asset 'https://dl.google.com/android/repository/commandlinetools-win-15859902_latest.zip' $zip
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne '90ae805d20434428bffcb699c290860f19bb5f66a67e6b330067e3de801fb04a') { throw 'Android tools checksum mismatch' }
        $sdk = Join-Path $toolRoot 'android-sdk'
        $parent = Join-Path $sdk 'cmdline-tools'
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
        Expand-Archive -LiteralPath $zip -DestinationPath $parent -Force
        $source = Join-Path $parent 'cmdline-tools'
        $destination = Join-Path $parent 'latest'
        if ((Test-Path -LiteralPath $source) -and -not (Test-Path -LiteralPath $destination)) {
            if (-not ([System.IO.Path]::GetFullPath($source).StartsWith($projectRoot + '\'))) { throw 'SDK path outside workspace' }
            Rename-Item -LiteralPath $source -NewName 'latest'
        }
        Write-Output 'Android command line tools extracted; SDK packages are installed separately.'
    }
    'git' {
        $headers = @{ 'User-Agent' = 'MemoWeave-Development' }
        $release = Invoke-RestMethod -Uri 'https://api.github.com/repos/git-for-windows/git/releases/latest' -Headers $headers
        $asset = $release.assets | Where-Object { $_.name -match '^MinGit-.*-64-bit\.zip$' } | Select-Object -First 1
        if (-not $asset) { throw 'Official MinGit asset not found' }
        $zip = Join-Path $downloadRoot $asset.name
        Get-Asset $asset.browser_download_url $zip
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $toolRoot 'mingit') -Force
        Write-Output ('Git installed: ' + $release.tag_name)
    }
}
