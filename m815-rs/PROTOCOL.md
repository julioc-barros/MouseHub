# Protocolo do Redragon M815 (USB / dongle 2.4G)

Extraido por engenharia reversa do software oficial ("Mouse Drive Beta" 1.0.0.43, .NET WinForms + `HIDUsb.dll`
nativo embutido via Costura). Fonte: codigo C# decompilado (ilspycmd) e desmontagem do `hidusb32.dll` (build debug).

**Status:** derivado de analise estatica. **Validado em hardware real (dongle 3554:F5D5, mouse offline):** abertura da colecao `mi_01&col05`,
pacote de 17 bytes com checksum, resposta do comando `3` (online = 0) e leitura de flash (`8`). Tambem validados (mouse online no dongle): bateria (`4`: `[nivel%, carregando, mV_hi, mV_lo]`, tamanho `0`), versao (`18`), gravacao (`7`) de DPI e quantidade de estagios.
Ainda **nao validados em hardware**: macros, atalhos, iluminacao e botoes. Bluetooth: o mouse nao expoe este canal (ver "Bluetooth").
Detalhes extras do app oficial: o dongle ou o mouse dormindo respondem `online = 0`; o app oficial mostra "Device Offline, Please move mouse".

## Dispositivo
- VID `0x3554`; PID do mouse `0xF55E` (cabo), PID do dongle `0xF5D5`. Valores em base64 no `Config.ini` (`Redragon3554`, `RedragonF55E`, `RedragonF5D5`).
- Interface `mi_01`, colecao `col05` (caminho `...vid_3554&pid_f55e&mi_01&col05...`). Sensor PixArt PAW3311.

## Transporte
- `CreateFileW` (GENERIC_READ|WRITE, share 3, OPEN_EXISTING, FILE_FLAG_OVERLAPPED) em handles de leitura e escrita.
- Escrita: `WriteFile` de **17 bytes**, no minimo 8 ms entre pacotes, ate 5 tentativas; espera resposta de 1 s (5 s para `ClearSetting`).
- Leitura: `ReadFile` de 17 bytes (overlapped); descarta pacotes com checksum invalido.
- Falha de escrita: reenumera o dispositivo e tenta de novo.

## Pacote (17 bytes)
| byte | campo |
|---|---|
| 0 | Report ID `0x08` |
| 1 | comando |
| 2 | status (resposta) |
| 3-4 | endereco, big-endian |
| 5 | tamanho dos dados: 0 nos comandos sem argumento (online, bateria, versao, perfil), 1 em PCDriverStatus/SetConfig, `n` em leitura/escrita de flash (no teclado o bit `0x80` e ligado) |
| 6-15 | dados (10 bytes) |
| 16 | checksum = `0x55 - soma(bytes 0..15)` (mod 256) |

## Comandos
`1` Encryption (handshake, 4 bytes aleatorios em 6..9) · `2` PCDriverStatus (`[6]`=0/1) · `3` DeviceOnline · `4` BatteryLevel ·
`5` DonglePair · `6` GetPairState · `7` WriteFlash · `8` ReadFlash · `9` ClearSetting · `10` StatusChanged (notificacao) ·
`11` SetVidPid · `12` SetDescriptorString · `13` EnterUsbUpdateMode · `14` GetConfig · `15` SetConfig (`[6]`=id) ·
`16` ReadCidMid · `17` EnterMtkMode · `18` ReadVersion · `20/21` 4K dongle RGB · `22/23` LongRange.

Leitura de flash: pacotes `08 08 00 addr_hi addr_lo len` com `len <= 10`, avancando o endereco de 10 em 10.
Escrita: `08 07 00 addr_hi addr_lo len dados...` (ate 10 bytes). O app so envia os trechos que mudaram.

## Respostas (payload a partir do byte 6)
- Online: `d[0] != 0` (`d[1..3]` = endereco do dispositivo no dongle). Resposta com `status != 0` = pedido recusado (ex.: bateria com `len = 1`). Bateria: `d[0]` nivel (%), `d[1]` carregando, `d[2..3]` mV (big-endian).
- Versao: `d[0..1]` big-endian, formato `major.minor` em hex. StatusChanged: bits 0 DPI, 1 taxa, 2 config, 3 LED DPI, 4 LED logo, 5 barra, 6 bateria.

## Mapa da flash (0x1B00 = 6912 bytes)
Valores simples: par `[v, 0x55-v]`. Blocos: ultimo byte = `0x55 - soma`. Checksum errado => valor padrao.

| offset | conteudo | padrao |
|---|---|---|
| 0x00 / 0x02 / 0x04 | taxa de polling / max DPI (estagios) / DPI atual (deve ser < max) | 1 / 6 / 2 |
| 0x06, 0x08, 0x0A | xSpindown, ySpindown, silenceHeight | 0 |
| 0x0C + 4i | estagio DPI i (0..7): `x, y, ex, chk` | ff ff 00 |
| 0x2C + 4i | cor do estagio i: `r, g, b, chk` | ff ff ff |
| 0x4C | LED do DPI, 4 pares: modo, brilho, velocidade, ativo | 2, 0x80, 3, 1 |
| 0x60 + 4i | tecla i (0..15): `tipo, p1, p2, chk` | 0 |
| 0xA0 | barra de LED: `modo, r, g, b, vel, brilho, chk`; ativo em 0xA7 (par) | 1, ffffff, 8, 9; 1 |
| 0xA9 | debounce (ms) | 8 |
| 0xAB, 0xAF, 0xB1, 0xB3, 0xB5, 0xB9 | motion sync (padrao 1), correcao linear, ripple, luz off ao mover, sleep custom, economia do sensor | 0 |
| 0xAD / 0xB7 | tempo para apagar LEDs / sleep do sensor | 6 / 6 |
| 0x100 + 0x20i | atalho i (16) | - |
| 0x300 + 0x180i | macro i (16): nome(30) + contagem + ate 70 acoes | - |

Taxa de polling: `1`=1000 Hz, `2`=500, `4`=250, `8`=125, `0x10`=2000, `0x20`=4000.
Tipos de tecla: `0` desligada, `1` botao do mouse (mascara: 1 esq, 2 dir, 4 meio, 8 voltar, 0x10 avancar), `2` troca de DPI, `3` AC Pan,
`4` fire (velocidade, contagem), `5` atalho, `6` macro (id, repeticoes), `7` troca taxa, `9` troca perfil, `10` trava DPI.

## DPI (sensor 3311)
Codigo de tabela (`driver_sensor.h`, 50..10000 passo 50) gravado em x e y, `ex = 0`. De 10100 a 12000 (passo 100): codigo de `dpi/2` e `ex = 0x22`.

## Bluetooth
Em BLE o mouse e um HID padrao ("RW-BLE-1.0", RivieraWaves, VID `0x25A7` PID `0xFA6C`) com 4 reports (mouse, teclado, LED do teclado, consumer)
e servico Battery (`0x2A19`). Nao ha colecao vendor nem servico GATT customizado (confirmado no Windows, iOS e Android/nRF Connect).
O app oficial procura `3554:F55E/F5D5`, por isso mostra "Please Connect Your Gaming Device". So a bateria e acessivel por BT.

## Macros e atalhos (decodificados de `BufferToMacroKey` 0x7B30 / `BufferToShortcutKey` 0x7970 e inversas)
Acao: `[estado|tipo, valor_lo, valor_hi, ...]`. Estado nos 2 bits altos: `0x80` pressionada, `0x40` solta, `0` nenhum. Tipo nos 4 bits baixos:
`0` modificadora (mascara: LCtrl 1, LShift 2, LAlt 4, LWin 8, RCtrl 0x10, RShift 0x20, RAlt 0x40, RWin 0x80), `1` tecla (usage HID),
`2` midia (usage de consumer control), `3` energia, `4` botao do mouse (mascara), `5` mover XY.

- **Macro** (0x180 bytes em `0x300 + 0x180i`): `[0]` tamanho do nome (1..30), `[1..]` nome (Windows-1252), `[0x1F]` numero de acoes (2..70),
  acoes de 5 bytes a partir de `0x20`: `[estado|tipo, valor_lo, valor_hi, atraso_hi, atraso_lo]` (atraso em ms, 16 bits big-endian, depois da acao),
  seguidas de checksum `0x55 - soma(bytes 0x1F .. fim das acoes)`. O app oficial so grava nomes com menos de 30 caracteres.
- **Atalho** (0x20 bytes em `0x100 + 0x20i`): `[0]` numero de acoes (2..6), acoes de 3 bytes `[estado|tipo, lo, hi]` a partir de `[1]`,
  checksum `0x55 - soma(bytes 0 .. fim das acoes)`.
- Funcao de tecla `5` (shortcut) usa o atalho de mesmo indice; `6` (macro) usa `p1` = indice da macro e `p2` = repeticoes.

## Dongle (decodificado do HIDUsb.dll, nao testado)
`5` pareamento (`[6]`=cid, `[7]`=mid opcionais), `6` estado do pareamento (campo de tamanho = `0x80`), `13` modo de atualizacao USB (tamanho `0x80`),
`22` longo alcance (`[6]`=0/1). Em modo teclado o bit `0x80` do tamanho e ligado em todos os comandos.

## Ainda nao decodificado
Atualizacao de firmware (`UsbUpgrade_*`, modo boot), RGB do dongle 4K (cmds 20/21), `ReadCidMid` e a rotina de "otimizacao de bateria" do app
(suaviza o nivel mostrado; nao e protocolo). O handshake `Encryption` (cmd 1) e enviado pelo HIDUsb.dll, mas nao foi confirmado que o mouse o exija.

## Attack Shark X11 (VID 0x1D57, PID 0xFA55 = mouse por cabo / 0xFA60 = dongle 2.4G)
Extraido do app oficial (`AttackShark.exe`, pagina 4 de 18 do app generico) capturando `HidD_SetFeature`/`GetFeature` com Frida, e conferido no hardware
lendo de volta. O app oficial **nao le o mouse** (mostra o perfil guardado no PC e sobrescreve o mouse ao aplicar).
- Transporte: colecao HID `MI_02 col04` (usage page `0x0B`), relatorios de feature. Escrita: `HidD_SetFeature` com o relatorio (id, tamanho): `06` 9 bytes (polling),
  `05` 15 (luz/estagio ativo), `04` 56 (configuracao). A colecao `0x0A` (col03) manda notificacoes de 5 bytes. O primeiro envio apos ficar parado falha (0x1F): repita.
- **Leitura:** `SET a0 <id> <tamanho> 00 01 00 00 00`, esperar ~70 ms, `GET a0` (status) e `GET <id>`; a resposta pode vir atrasada (confira id e tamanho). Com a API
  `HidD_GetFeature` direta o relatorio vem inteiro (o hidapi so informa 6 bytes retornados, mas o buffer esta completo).
- **Polling (`06`):** `06 09 01 <codigo> <0xFF-codigo> 00 00 00 00`; 1=1000, 2=500, 4=250, 8=125 Hz.
- **Bloco de configuracao (`04`):** `b[3]` correcao de linha; `b[5]=0x3F` mascara de estagios; `b[6]`,`b[7]` mascaras de faixa alta por estagio (bit i = estagio i+1);
  `b[8..14]` codigo de DPI dos 6 estagios; `b[16]` bit 0 = estagio 1 em faixa alta; `b[24]` ainda sem significado (NAO e a quantidade de estagios); `b[25..43]` cor RGB dos 6
  estagios (padrao: vermelho, verde, azul, amarelo, ciano, magenta); checksum = soma de `b[3..50]` em 16 bits big-endian em `b[50..52]`.
  Codigo de DPI: `floor(DPI/42,5)` ate 10000 (passo 50, verificado em 800, 1000, 1600, 1750, 3200, 6600, 7550); faixa alta (flag): `floor(DPI/85)` (verificado 12000..20000)
  e 22000 = 129 (escala 170). 11000 colide com 22000 (codigo 129).
- **Luz (`05`):** `05 0f 01 <estagio<<4> 02 a8 R G B 01 04 01 <chk> 00 00`, chk = `(soma(b[0..12]) - 0x16) & 0xFF`. O byte 3 escolhe o **estagio ativo** (0x00 = estagio 1 ... 0x50 = estagio 6) e o LED
  mostra a cor desse estagio (bloco `04`); o RGB do proprio `05` nao muda o LED visivel (funcao ainda desconhecida).
- Uso: `m815 x11 --read`, `--hz 500`, `--dpi ESTAGIO DPI`.
