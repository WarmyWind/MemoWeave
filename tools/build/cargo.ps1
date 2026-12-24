param([Parameter(ValueFromRemainingArguments=$true)][string[]]$CargoArgs)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/native-env.ps1"
$ErrorActionPreference = 'Continue'
& cargo @CargoArgs
exit $LASTEXITCODE
