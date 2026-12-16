# Static Windows PowerShell 5.1 helper. No recording files, network or evaluated input.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$utf8 = [System.Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8
$reader = [IO.StreamReader]::new([Console]::OpenStandardInput(), $utf8)
function Send-VoiceMessage([string]$kind, [string]$text = '', $id = $null) {
    $message = @{kind=$kind; text=$text; playback_id=$id}
    [Console]::WriteLine((ConvertTo-Json -InputObject $message -Compress))
    [Console]::Out.Flush()
}

$recognizer = $synth = $prompt = $playback = $null
$paused = $false
$blockedUntil = [DateTime]::MinValue
$errorMessage = '请在 Windows 语言设置中安装所选语言的语音识别包。'
try {
    $language = $reader.ReadLine()
    if ($language -notin @('zh-CN','en-US')) { return }
    # A session transition can leave the focused webview alive. Stop capturing on
    # lock, user switch, disconnect or logoff, independently of window focus.
    $errorMessage = '无法监测 Windows 锁屏状态，已停用语音。'
    Register-ObjectEvent -InputObject ([Microsoft.Win32.SystemEvents]) -EventName SessionSwitch -SourceIdentifier VoiceSessionSwitch
    $errorMessage = '请在 Windows 语言设置中安装所选语言的语音识别包。'
    Add-Type -AssemblyName System.Speech
    $info = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |
        Where-Object { $_.Culture.Name -eq $language } | Select-Object -First 1
    if (!$info) { throw 'language' }
    $recognizer = [System.Speech.Recognition.SpeechRecognitionEngine]::new($info)
    $recognizer.LoadGrammar([System.Speech.Recognition.DictationGrammar]::new())
    $controls = if ($language -eq 'zh-CN') {
        '停一下','暂停播报','别念了','继续讲','接着说','继续播报','打开第二篇','读摘要','讲结论','依据呢','看分析结果',
        '看数据','看验证计划','看观测结果','有什么变化','运行已锁定的两组比较'
    } else {
        'pause','stop speaking','resume','continue speaking','read the abstract','open the second paper'
    }
    $builder = [System.Speech.Recognition.GrammarBuilder]::new()
    $builder.Culture = $info.Culture
    $builder.Append([System.Speech.Recognition.Choices]::new([string[]]$controls))
    $recognizer.LoadGrammar([System.Speech.Recognition.Grammar]::new($builder))
    foreach ($name in 'SpeechRecognized','SpeechHypothesized','SpeechRecognitionRejected','RecognizeCompleted') {
        Register-ObjectEvent -InputObject $recognizer -EventName $name -SourceIdentifier $name
    }

    try {
        $synth = [System.Speech.Synthesis.SpeechSynthesizer]::new()
        $voice = $synth.GetInstalledVoices($info.Culture) | Where-Object Enabled | Select-Object -First 1
        if (!$voice) { throw 'voice' }
        $synth.SelectVoice($voice.VoiceInfo.Name)
        Register-ObjectEvent -InputObject $synth -EventName SpeakCompleted -SourceIdentifier SpeakCompleted
    } catch {
        if ($synth) { $synth.Dispose() }
        $synth = $null
    }
    $errorMessage = '无法使用麦克风。请检查默认录音设备和 Windows 麦克风隐私设置。'
    $recognizer.SetInputToDefaultAudioDevice()
    $recognizer.RecognizeAsync([System.Speech.Recognition.RecognizeMode]::Multiple)
    Send-VoiceMessage 'listening'
    if (!$synth) { Send-VoiceMessage 'warning' '未找到对应的 Windows 朗读语音。可继续语音输入和阅读字幕。' }
    $errorMessage = '离线语音中断，请检查麦克风、扬声器和 Windows 语音包。'
    $line = $reader.ReadLineAsync()
    $lastPartial = [DateTime]::MinValue
    while ($true) {
        $action = $null
        if ($line.IsCompleted) {
            $raw = $line.GetAwaiter().GetResult()
            if ($null -eq $raw) { break }
            $line = $reader.ReadLineAsync()
            $action = ConvertFrom-Json -InputObject $raw
        }
        foreach ($record in @(Get-Event)) {
            Remove-Event -EventIdentifier $record.EventIdentifier
            $details = $record.SourceEventArgs
            switch ($record.SourceIdentifier) {
                'VoiceSessionSwitch' {
                    if ($details.Reason.ToString() -in 'SessionLock','ConsoleDisconnect','RemoteDisconnect','SessionLogoff') {
                        Send-VoiceMessage 'error' 'Windows 已锁屏或会话已断开，已关闭语音。'
                        return
                    }
                }
                'RecognizeCompleted' { throw 'recognition ended' }
                'SpeakCompleted' {
                    if ($prompt -and [object]::ReferenceEquals($details.Prompt, $prompt)) {
                        $prompt = $null
                        $paused = $false
                        $blockedUntil = [DateTime]::Now.AddMilliseconds(350)
                        if ($details.Error) { Send-VoiceMessage 'warning' '朗读中断，请检查系统输出设备。' }
                        Send-VoiceMessage 'ended' '' $playback
                        $playback = $null
                    }
                }
                'SpeechHypothesized' {
                    if ((!$prompt -or $paused) -and [DateTime]::Now -gt $blockedUntil -and
                        ([DateTime]::Now - $lastPartial).TotalMilliseconds -ge 200) {
                        $lastPartial = [DateTime]::Now
                        Send-VoiceMessage 'partial' $details.Result.Text
                    }
                }
                'SpeechRecognized' {
                    $result = $details.Result
                    $text = $result.Text.Trim()
                    # Playback can only pause itself. Recognitions from its audio, even
                    # if delivered after synthesis finishes, cannot become research turns.
                    if ($prompt -and !$paused) {
                        if (!$action -and $result.Confidence -ge 0.5 -and
                            $text -match '^(停一下|暂停播报|别念了|pause|stop speaking)[。.!！]?$') {
                            $action = @{ kind='pause' }
                        }
                    } elseif ($result.Audio -and $result.Audio.StartTime -gt $blockedUntil) {
                        if ($result.Confidence -lt 0.45 -or $text.Length -gt 2000) {
                            Send-VoiceMessage 'warning' '未听清这句话，已跳过。请靠近麦克风再说一遍。'
                        } elseif ($paused -and !$action -and
                            $text -match '^(继续讲|接着说|继续播报|继续|resume|continue speaking)[。.!！]?$') {
                            $action = @{ kind='resume' }
                        } elseif ($text.Length -gt 0) {
                            Send-VoiceMessage 'final' $text
                        }
                    }
                }
                'SpeechRecognitionRejected' {
                    if (!$prompt -and [DateTime]::Now -gt $blockedUntil) {
                        Send-VoiceMessage 'warning' '这句话未能识别。请再说一遍。'
                    }
                }
            }
        }
        if ($action) {
            switch ($action.kind) {
                'play' {
                    if (!$synth) {
                        Send-VoiceMessage 'warning' '没有可用的朗读语音，请查看文字。'
                        Send-VoiceMessage 'ended' '' $action.playback_id
                        break
                    }
                    if ($prompt) { $synth.SpeakAsyncCancelAll() }
                    if ($paused) { $synth.Resume() }
                    $paused = $false
                    $playback = $action.playback_id
                    $prompt = $synth.SpeakAsync([string]$action.text)
                    Send-VoiceMessage 'speaking' '' $playback
                }
                'pause' {
                    if ($prompt -and !$paused) {
                        $synth.Pause()
                        $paused = $true
                        $blockedUntil = [DateTime]::Now.AddMilliseconds(350)
                        Send-VoiceMessage 'paused' '' $playback
                    }
                }
                'resume' {
                    if ($prompt -and $paused) {
                        $synth.Resume()
                        $paused = $false
                        Send-VoiceMessage 'speaking' '' $playback
                    }
                }
            }
        }
        [Threading.Thread]::Sleep(35)
    }
} catch {
    Send-VoiceMessage 'error' $errorMessage
} finally {
    if ($recognizer) { $recognizer.Dispose() }
    if ($synth) { $synth.Dispose() }
    $reader.Dispose()
}
