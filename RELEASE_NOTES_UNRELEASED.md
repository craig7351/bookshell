# Unreleased

- **Telnet connections** on Windows, Linux and macOS. Save a host and port, then sign in from the terminal tab.
- **Telnet 連線**支援 Windows、Ubuntu 與 macOS。儲存主機與連接埠後，可在終端分頁登入。
- **Serial (COM) — Windows only.** Open a local COM port in a terminal tab with configurable baud rate, framing, flow control, and line endings. On Ubuntu and macOS, imported Serial profiles are retained and marked Windows only.
- **串列埠連線（僅限 Windows 版）**。可在終端分頁開啟本機 COM 埠並調整鮑率、資料格式、流量控制和換行。Ubuntu 與 macOS 會保留匯入的 Serial 連線並標示僅限 Windows。
- **Command button groups.** Give a button an optional group, then pick a group from the dropdown on the command bar to show only those buttons. Xshell `.qbl` imports are grouped under the file name.
- **命令按鈕群組**。按鈕可設定群組，再從命令列左側的下拉選單切換，只顯示該群組的按鈕。從 Xshell `.qbl` 匯入的按鈕會以檔名作為群組。
- **X11 forwarding for SSH.** Enable it on an SSH connection to run remote GUI apps such as `gedit` and see their windows locally. Needs a local X server (on Windows, e.g. VcXsrv) and `X11Forwarding yes` on the server; BOOKSHELL prints an install hint in the terminal when no X server is running.
- **SSH X11 轉送**。在 SSH 連線勾選後，可在遠端執行 `gedit` 等 GUI 程式並在本機顯示視窗。需要本機 X Server（Windows 可用 VcXsrv）以及伺服器端 `X11Forwarding yes`；偵測不到 X Server 時會在終端顯示安裝提示。
- **Side terminal fills the right column** when it is the only panel open there in the right-split layout.
- 右側分欄版面中只開 **Side Terminal** 時，終端會填滿整個右側欄。
