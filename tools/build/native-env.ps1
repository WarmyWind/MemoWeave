# Dot-source before cargo commands. Only changes this process environment.
$nativeRoot = Join-Path $PSScriptRoot '../../.tools/portable-toolchain/msvc'
if (Test-Path -LiteralPath $nativeRoot) {
    $nativeRoot = (Resolve-Path -LiteralPath $nativeRoot).Path
    $vc = @(Get-ChildItem -LiteralPath "$nativeRoot/VC/Tools/MSVC" -Directory)
    $sdk = @(Get-ChildItem -LiteralPath "$nativeRoot/Windows Kits/10/Include" -Directory)
    if ($vc.Count -ne 1 -or $sdk.Count -ne 1) { throw 'Ambiguous portable toolchain versions' }
    $env:VCToolsInstallDir = $vc[0].FullName + '\'
    $env:VCINSTALLDIR = "$nativeRoot/VC/"
    $env:VSINSTALLDIR = "$nativeRoot/"
    $env:VSCMD_ARG_HOST_ARCH = 'x64'
    $env:VSCMD_ARG_TGT_ARCH = 'x64'
    $env:WindowsSdkDir = "$nativeRoot/Windows Kits/10/"
    $env:WindowsSDKVersion = $sdk[0].Name + '\'
    $env:INCLUDE = "$($vc[0].FullName)/include;$($sdk[0].FullName)/ucrt;$($sdk[0].FullName)/shared;$($sdk[0].FullName)/um;$($sdk[0].FullName)/winrt"
    $env:LIB = "$($vc[0].FullName)/lib/x64;$nativeRoot/Windows Kits/10/Lib/$($sdk[0].Name)/ucrt/x64;$nativeRoot/Windows Kits/10/Lib/$($sdk[0].Name)/um/x64"
    $env:PATH = "$($vc[0].FullName)/bin/Hostx64/x64;$nativeRoot/Windows Kits/10/bin/$($sdk[0].Name)/x64;$env:PATH"
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "$($vc[0].FullName)/bin/Hostx64/x64/link.exe"
}
