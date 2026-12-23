# Driver do microfone virtual do Nítido

Cria dois dispositivos de áudio ligados por dentro: o que toca em **Nítido Entrada** sai em **Nítido Microfone**. 48 kHz, 16 bits ou float32, 1 ou 2 canais.

## Situação (23/12/2026): compila, nunca foi carregado
**Nunca foi instalado nem carregado no Windows.** Há `.sys` e `.cat`, mas sem assinatura.

`compilar.cmd` faz tudo e não assina nem instala nada. Saída em `saida\pacote`. Usa o pacote NuGet `Microsoft.Windows.WDK.x64` 10.0.26100.6584 extraído em `..\wdk\pkg` (assinaturas da Microsoft e do NuGet conferidas), o SDK 10.0.26100 e o Visual Studio 2022. Não precisa da extensão do WDK. O `.vcxproj` exige a extensão e não foi testado.

Verificado:
- Compila com `/W4 /WX` e com a análise estática com as regras de driver (`compilar.cmd analise`), sem avisos.
- InfVerif `/w`, `/h` e `/u`: INF válido. Inf2Cat: sem erros nem avisos.
- `test\testar.cmd`: núcleo e os quatro `.cpp` sobre um PortCls de imitação, com falhas de memória, energia e threads concorrentes.

Não verificado: tudo o que depende do Windows de verdade (carregar, aparecer na lista de som, passar áudio, HVCI, Driver Verifier). Compilado sem as bibliotecas com mitigação Spectre, que não estão instaladas no Visual Studio.

## O que falta, em ordem
1. ~~Preparar o WDK~~ feito.
2. ~~Compilar~~ feito.
3. **Testar só em máquina virtual com snapshot.** Um erro aqui é tela azul. Dentro da VM, e nunca no PC de uso, liga-se a assinatura de teste.
   - Driver Verifier no `NitidoVirtualMic.sys` (opções padrão, mais low resources) e integridade de memória (HVCI) ligada.
   - Tocar na Entrada e gravar no Microfone por horas; abrir e fechar centenas de vezes; Discord, WhatsApp e Meet.
   - Suspender, hibernar, desligar com áudio ativo; desabilitar, atualizar e remover o dispositivo com áudio ativo.
   - Conferir que a saída e o microfone padrão **não mudaram** depois de instalar.
4. **Conta no Partner Center** (Windows Hardware Developer Program). A Microsoft valida a identidade de quem se inscreve. É incerto se aceita pessoa física; em geral pede empresa registrada.
5. **Certificado EV** de assinatura de código, pago e renovado periodicamente. É exigido para o envio. Preço e prazo dependem da certificadora.
6. **Assinatura por attestation**: empacotar `.sys`, `.inf`, `.pdb` e `.cat` em um CAB, assinar com o EV e enviar. A Microsoft devolve o pacote com o catálogo dela, e é esse que vai no instalador.
   - A documentação atual descreve attestation como "para testes" e não a publica no Windows Update para o público. A mesma página diz que o Windows 10 aceita drivers assim; ela não cita o Windows 11. Há neste PC (Windows 11) um driver de terceiros com catálogo de attestation instalado, e o Windows valida a assinatura dele.
   - É incerto se essa política vai endurecer. O caminho recomendado pela Microsoft é o WHCP, com os testes do HLK.

## Pontos incertos do projeto
- O INF usa `NeverSetAsDefaultEndpoint` nos dois lados, porque o Windows 10/11 tende a eleger como padrão um dispositivo recém-instalado. Efeito colateral: o usuário também não consegue tornar o "Nítido Microfone" padrão; precisa escolhê-lo em cada app. Para liberar só o microfone, separar o valor por lado e deixar `0x107` na Entrada.
- O driver não declara modos de processamento (RAW/DEFAULT). Drivers antigos funcionam assim, mas a documentação pede ao menos um modo. Verificar na VM.
- Não chama `PcUnregisterAdapterPowerManagement`; supõe que o PortCls solta a referência na remoção. O Verifier acusa se não for assim.
- O Windows Update não entrega este driver: atualizações vêm pelo instalador do Nítido.

## Gerar o instalador com o driver
Na pasta `installer`:

    set NITIDO_EXE=C:\caminho\Nitido.exe
    set NITIDO_DRIVER_DIR=C:\pasta\com\os\3\arquivos\assinados
    cargo build --release

Sem `NITIDO_DRIVER_DIR`, o instalador sai sem o microfone virtual e avisa isso na tela. Com um pacote que o Windows não aceite, instala só o aplicativo e explica o motivo.
