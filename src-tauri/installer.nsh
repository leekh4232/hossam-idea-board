; 설치기는 실행 파일을 연 프로세스를 다시 시작 관리자로 살피고, 끝낼 권한이 없는 것이 있으면
; 「닫을 권한이 부족합니다」로 멈춘다. 윈도우의 서비스도 앱이 끝난 직후의 실행 파일을 몇 초 열어 두므로
; 파일이 풀릴 때까지 최대 20초 기다린다. 업데이트가 아닌데 앱이 켜져 있으면 설치기가 바로 묻게 둔다.
!macro NSIS_HOOK_PREINSTALL
  ${For} $R8 1 100
    ${If} $UpdateMode <> 1
      nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
      Pop $R9
      ${If} $R9 = 0
        ${ExitFor}
      ${EndIf}
    ${EndIf}

    !insertmacro RestartManager_StartSession $RestartManagerSession
    ${If} $RestartManagerSession == ""
      ${ExitFor}
    ${EndIf}
    !insertmacro RestartManager_RegisterFile $RestartManagerSession "$INSTDIR\${MAINBINARYNAME}.exe"
    StrCpy $R9 0
    ${If} $0 = 0
      System::Call 'RSTRTMGR::RmGetList(p $RestartManagerSession, *i .r1, *i .r2, p 0, *i .r3) i .R9'
    ${EndIf}
    !insertmacro RestartManager_EndSession $RestartManagerSession
    ${If} $R9 <> ${ERROR_MORE_DATA}
      ${ExitFor}
    ${EndIf}
    Sleep 200
  ${Next}
!macroend
