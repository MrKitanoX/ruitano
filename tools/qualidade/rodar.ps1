# Qualidade e custo do filtro, em um comando (PowerShell, a partir de qualquer pasta):
#   tools\qualidade\rodar.ps1            mede e compara com a ultima referencia gravada, se houver
#   tools\qualidade\rodar.ps1 -Gravar    mede e grava as saidas de agora como referencia
#   tools\qualidade\rodar.ps1 -Original  compara com o DeepFilterNet original (compila o tract: demora mais)
# A fala vem do SAPI do Windows direto para arquivo: nada toca nos alto-falantes.
param([switch]$Gravar, [switch]$Original, [int]$Voltas = 7)
$ErrorActionPreference = 'Stop'
$dados = Join-Path $PSScriptRoot 'dados'
New-Item -ItemType Directory -Force $dados | Out-Null
function New-Speech($nome, $ssml) {
    $wav = Join-Path $dados $nome
    if (Test-Path $wav) { return }
    Add-Type -AssemblyName System.Speech
    $f = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(48000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
    $s = New-Object System.Speech.Synthesis.SpeechSynthesizer
    $s.SetOutputToWaveFile($wav, $f)
    $s.SpeakSsml("<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='en-US'>$ssml</speak>")
    $s.Dispose()
}
New-Speech 'fala.wav' "Hey, can you hear me now? I just switched to the new microphone.<break time='500ms'/> She sells fresh fish and thick chips at six o'clock, just past the chapel. <prosody rate='fast'>Quick, push the left flank before they plant the bomb!</prosody><break time='800ms'/> <prosody pitch='low'>The five boxing wizards jump quickly, whispering something strange about the weather.</prosody> <prosody volume='soft'>And this last part is spoken softly, so it should not vanish.</prosody>"
New-Speech 'fundo1.wav' "<prosody pitch='x-low' rate='fast'>Yesterday we went to the market and bought apples, bread, cheese and a very large watermelon, which nobody wanted to carry home, so we took a taxi and argued about the price all the way back.</prosody>"
New-Speech 'fundo2.wav' "<prosody pitch='x-high' rate='slow'>The train to the airport leaves every twenty minutes from platform nine, but on Sundays it only runs once an hour.</prosody>"
$modo = if ($Original) { 'original' } elseif ($Gravar) { 'gravar' } else { 'comparar' }
$extra = if ($Original) { '--features', 'original' } else { @() }
# Mesmas versoes de biblioteca do app: sem isto o cargo pegaria um tract mais novo e mediria outra coisa.
Copy-Item (Join-Path $PSScriptRoot '..\..\Cargo.lock') (Join-Path $PSScriptRoot 'Cargo.lock') -Force
Push-Location $PSScriptRoot
try { cargo run --release -q @extra -- $dados $modo $Voltas } finally { Pop-Location }
exit $LASTEXITCODE
