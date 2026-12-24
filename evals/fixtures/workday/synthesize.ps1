[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Requests,
    [Parameter(Mandatory)][string]$OutputDirectory
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType=WindowsRuntime]
$streamType = [Windows.Media.SpeechSynthesis.SpeechSynthesisStream, Windows.Media.SpeechSynthesis, ContentType=WindowsRuntime]
$null = [Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType=WindowsRuntime]
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.IsGenericMethodDefinition -and $_.GetParameters().Count -eq 1 -and
    $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
} | Select-Object -First 1

function Complete-Operation($Operation, [Type]$ResultType) {
    $task = $asTask.MakeGenericMethod($ResultType).Invoke($null, @($Operation))
    if (!$task.Wait([TimeSpan]::FromSeconds(30))) { throw 'Speech synthesis operation timed out' }
    $task.Result
}

$output = (Resolve-Path -LiteralPath $OutputDirectory).Path
$entries = Get-Content -LiteralPath $Requests -Encoding utf8 -Raw | ConvertFrom-Json
$voices = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices
$synthesizer = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
try {
    foreach ($entry in $entries) {
        if ($entry.id -notmatch '^AU[0-9]{2}-[0-9]{2}$') { throw 'Invalid fixture utterance ID' }
        $voice = $voices | Where-Object DisplayName -eq $entry.voice | Select-Object -First 1
        if (!$voice) { throw "Required offline voice missing: $($entry.voice)" }
        $synthesizer.Voice = $voice
        $stream = Complete-Operation ($synthesizer.SynthesizeTextToStreamAsync($entry.text)) $streamType
        try {
            $reader = [Windows.Storage.Streams.DataReader]::new($stream)
            try {
                $length = [uint32]$stream.Size
                if ($length -lt 44 -or $length -gt 16000000) { throw 'Invalid synthesized WAV size' }
                $loaded = Complete-Operation ($reader.LoadAsync($length)) ([uint32])
                if ($loaded -ne $length) { throw 'Incomplete synthesized WAV' }
                $bytes = New-Object byte[] ([int]$length)
                $reader.ReadBytes($bytes)
                [IO.File]::WriteAllBytes((Join-Path $output ($entry.id + '.wav')), $bytes)
            } finally { $reader.Dispose() }
        } finally { $stream.Dispose() }
    }
} finally { $synthesizer.Dispose() }
