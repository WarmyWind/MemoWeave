; The silent NSIS extractor can skip an unwritable file and continue.
!include "${__FILEDIR__}\windows-uninstall-cleanup.nsh"

!macro MemoWeaveRequireRuntimeFile RELATIVE_PATH
  IfFileExists "$INSTDIR\local-runtime\${RELATIVE_PATH}" +3
  StrCpy $0 "${RELATIVE_PATH}"
  Goto memoweave_runtime_missing
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  !insertmacro MemoWeaveRequireRuntimeFile "python\python.exe"
  !insertmacro MemoWeaveRequireRuntimeFile "python\python311.dll"
  !insertmacro MemoWeaveRequireRuntimeFile "python\msvcp140.dll"
  !insertmacro MemoWeaveRequireRuntimeFile "python\msvcp140_1.dll"
  !insertmacro MemoWeaveRequireRuntimeFile "python\vcruntime140.dll"
  !insertmacro MemoWeaveRequireRuntimeFile "python\vcruntime140_1.dll"
  !insertmacro MemoWeaveRequireRuntimeFile ".venv\Lib\site-packages\onnxruntime\capi\onnxruntime.dll"
  !insertmacro MemoWeaveRequireRuntimeFile ".venv\Lib\site-packages\sherpa_onnx\lib\onnxruntime.dll"
  !insertmacro MemoWeaveRequireRuntimeFile "workers\execution\discover.py"
  !insertmacro MemoWeaveRequireRuntimeFile "workers\execution\agy_acp.py"
  !insertmacro MemoWeaveRequireRuntimeFile "workers\execution\handshake.py"
  !insertmacro MemoWeaveRequireRuntimeFile "workers\execution\bridge.py"
  !insertmacro MemoWeaveRequireRuntimeFile "specs\reporting\report-ast.schema.json"
  !insertmacro MemoWeaveRequireRuntimeFile ".tools\llama\llama-tokenize.exe"
  !insertmacro MemoWeaveRequireRuntimeFile "data\models\token_meter\Qwen3-4B-vocab.gguf"
  Goto memoweave_runtime_checked

  memoweave_runtime_missing:
    DetailPrint "Missing local runtime file $0"
    IfSilent memoweave_runtime_abort
    StrCmp $PassiveMode 1 memoweave_runtime_abort
    StrCmp $LANGUAGE 2052 0 memoweave_runtime_english
    MessageBox MB_OK|MB_ICONSTOP "织记安装未完成，缺少本机运行库。$\r$\n$0"
    Goto memoweave_runtime_abort
  memoweave_runtime_english:
    MessageBox MB_OK|MB_ICONSTOP "MemoWeave installation is incomplete. A local runtime file is missing.$\r$\n$0"
  memoweave_runtime_abort:
    Pop $0
    SetErrorLevel 2
    Abort

  memoweave_runtime_checked:
    Pop $0
!macroend
