; The new program is written beside the old one, then the two change places. A full disk
; or a power cut leaves a program that starts, and an update can leave Axial open meanwhile.
!macro NSIS_HOOK_PREINSTALL
  ${IfNot} ${Silent}
  ${OrIf} $UpdateMode <> 1
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ${EndIf}

  ClearErrors
  File "/oname=${MAINBINARYNAME}.new" "${MAINBINARYSRCPATH}"
  FileOpen $0 "$INSTDIR\${MAINBINARYNAME}.new" a
  System::Call 'kernel32::FlushFileBuffers(p r0)'
  FileClose $0
  Delete "$INSTDIR\${MAINBINARYNAME}.old"
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    Rename "$INSTDIR\${MAINBINARYNAME}.exe" "$INSTDIR\${MAINBINARYNAME}.old"
  ${EndIf}
  ${IfNot} ${Errors}
    Rename "$INSTDIR\${MAINBINARYNAME}.new" "$INSTDIR\${MAINBINARYNAME}.exe"
  ${EndIf}
  ${If} ${Errors}
    ${IfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      Rename "$INSTDIR\${MAINBINARYNAME}.old" "$INSTDIR\${MAINBINARYNAME}.exe"
    ${EndIf}
    Delete "$INSTDIR\${MAINBINARYNAME}.new"
    Abort "$(notReplaced)"
  ${EndIf}
  ; Axial deletes it at the next start when it still runs.
  Delete "$INSTDIR\${MAINBINARYNAME}.old"

  ; The installer's own step finds the program in place.
  SetOverwrite off
!macroend

!macro NSIS_HOOK_POSTINSTALL
  SetOverwrite on
!macroend
