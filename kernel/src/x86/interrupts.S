.text
.globl kiwi_load_tables
kiwi_load_tables:
    lgdt [rdi]
    push 8
    lea rax, [rip + 1f]
    push rax
    retfq
1:
    mov ax, 16
    mov ds, ax
    mov es, ax
    mov ss, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax
    mov ax, 40
    ltr ax
    lidt [rsi]
    ret

.macro EXCEPTION n has_error=0
    .globl kiwi_vector_\n
kiwi_vector_\n:
    .if !\has_error
        push 0
    .endif
    push \n
    jmp kiwi_interrupt
.endm

EXCEPTION 0
EXCEPTION 1
EXCEPTION 2
EXCEPTION 3
EXCEPTION 4
EXCEPTION 5
EXCEPTION 6
EXCEPTION 7
EXCEPTION 8 1
EXCEPTION 9
EXCEPTION 10 1
EXCEPTION 11 1
EXCEPTION 12 1
EXCEPTION 13 1
EXCEPTION 14 1
EXCEPTION 15
EXCEPTION 16
EXCEPTION 17 1
EXCEPTION 18
EXCEPTION 19
EXCEPTION 20
EXCEPTION 21 1
EXCEPTION 22
EXCEPTION 23
EXCEPTION 24
EXCEPTION 25
EXCEPTION 26
EXCEPTION 27
EXCEPTION 28
EXCEPTION 29 1
EXCEPTION 30 1
EXCEPTION 31
EXCEPTION 32
EXCEPTION 36
EXCEPTION 128
EXCEPTION 255

kiwi_interrupt:
    cld
    push rax
    push rcx
    push rdx
    push rbx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov r12, rsp
    sub rsp, 512
    and rsp, -16
    fxsave64 [rsp]
    mov rdi, r12
    mov rsi, rsp
    call kiwi_dispatch
    test rax, rax
    jz kiwi_return_kernel
    fxrstor64 [rsp]
    mov rsp, r12

kiwi_restore:
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rbx
    pop rdx
    pop rcx
    pop rax
    add rsp, 16
    iretq

.globl kiwi_run_user
kiwi_run_user:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    sub rsp, 520
    fxsave64 [rsp]
    mov [rip + kiwi_resume_stack], rsp
    fxrstor64 [rsi]
    mov rsp, rdi
    jmp kiwi_restore

kiwi_return_kernel:
    mov rsp, [rip + kiwi_resume_stack]
    fxrstor64 [rsp]
    add rsp, 520
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret

.bss
.p2align 3
kiwi_resume_stack:
    .zero 8
