; 앱 안의 업데이트는 설치기를 띄운 직후에 앱을 끝낸다. 끝나는 도중에 설치기가 앱을 살피면
; 「닫을 권한이 부족합니다」로 멈추므로, 앱이 다 끝날 때까지 최대 10초 기다린다.
!macro NSIS_HOOK_PREINSTALL
  ${If} $UpdateMode = 1
    ${For} $R8 1 50
      nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
      Pop $R9
      ${If} $R9 <> 0
        ${ExitFor}
      ${EndIf}
      Sleep 200
    ${Next}
  ${EndIf}
!macroend
