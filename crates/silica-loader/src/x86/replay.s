# x86-64 thunk of `replay_install` for arm64ec (native ARM64 Wine), where
# Rust builds no x86-64 code: the same as `silica_replay_thunk` in replay.rs,
# with the statics it reads and the four calls through absolute addresses
# that `place_x86` writes over the placeholders. No unwind data (the one in
# replay.rs has it). Regenerate replay_blob.rs with tools/macos/x86-blobs.sh.
.intel_syntax noprefix
.text
.macro RUN
    lea rsi, [rbp + 0x30]
    lea rdi, [rsp + 0x20]
    mov ecx, 8
    rep movsq
    mov rcx, [rsp + 0x80]
    mov rdx, [rsp + 0x88]
    mov r8, [rsp + 0x90]
    mov r9, [rsp + 0x98]
    mov r10, [rsp + 0xA0]
    movaps xmm0, [rsp + 0xB0]
    movaps xmm1, [rsp + 0xC0]
    movaps xmm2, [rsp + 0xD0]
    movaps xmm3, [rsp + 0xE0]
    call qword ptr [rbx]
.endm
.globl replay_thunk
replay_thunk:
    mov rax, qword ptr gs:[0x58]
    push rcx
    movabs rcx, 0x0BADC0DE0B000001
    add rax, [rcx]
    mov rax, [rax]
    movabs rcx, 0x0BADC0DE0B000002
    add rax, [rcx]
    pop rcx
    cmp byte ptr [rax], 0
    je 2f
    jmp qword ptr [r11]
2:
    push rbp
    mov rbp, rsp
    push rbx
    push rsi
    push rdi
    push r12
    sub rsp, 0x100
    mov [rsp + 0x80], rcx
    mov [rsp + 0x88], rdx
    mov [rsp + 0x90], r8
    mov [rsp + 0x98], r9
    mov [rsp + 0xA0], r10
    movaps [rsp + 0xB0], xmm0
    movaps [rsp + 0xC0], xmm1
    movaps [rsp + 0xD0], xmm2
    movaps [rsp + 0xE0], xmm3
    mov rbx, r11
    mov rcx, rbx
    movabs rax, 0x0BADC0DE0B000003
    call rax
    mov r12d, eax
3:
    test r12d, r12d
    jz 4f
    mov rcx, rbx
    mov edx, r12d
    movabs rax, 0x0BADC0DE0B000004
    call rax
    RUN
    dec r12d
    jmp 3b
4:
    mov rcx, rbx
    movabs rax, 0x0BADC0DE0B000005
    call rax
    RUN
    mov [rsp + 0xA8], rax
    movaps [rsp + 0xF0], xmm0
    mov rcx, rbx
    movabs rax, 0x0BADC0DE0B000006
    call rax
    mov rax, [rsp + 0xA8]
    movaps xmm0, [rsp + 0xF0]
    add rsp, 0x100
    pop r12
    pop rdi
    pop rsi
    pop rbx
    pop rbp
    ret
