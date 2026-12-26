; 설치기는 실행 파일을 연 프로세스 가운데 끝낼 권한이 없는 것이 있으면 「닫을 권한이 부족합니다」로 멈춘다.
; 윈도우의 서비스도 앱이 끝난 직후의 실행 파일을 몇 초 열어 두므로, 파일을 혼자 열 수 있을 때까지 최대 20초 기다린다.
; 업데이트가 아닌데 앱이 켜져 있으면 설치기가 바로 묻게 둔다.
; 다시 시작 관리자(RmGetList)로 되풀이해 살피면 안 된다. 한 번 부른 뒤로는 설치기 자신도 파일을 연 것으로 나온다.
!macro NSIS_HOOK_PREINSTALL
  ${For} $R8 1 100
    ${If} $UpdateMode <> 1
      nsis_tauri_utils::FindProcess "${MAINBINARYNAME}.exe"
      Pop $R9
      ${If} $R9 = 0
        ${ExitFor}
      ${EndIf}
    ${EndIf}
    ; 쓰기(GENERIC_WRITE)로, 함께 쓰지 않고(0), 있는 파일만(OPEN_EXISTING) 연다. 32는 다른 프로세스가 쓰는 중이라는 오류다.
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${MAINBINARYNAME}.exe", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p .r0 ?e'
    Pop $R9
    ${If} $R9 <> 32
      System::Call 'kernel32::CloseHandle(p r0)'
      ${ExitFor}
    ${EndIf}
    Sleep 200
  ${Next}
!macroend
