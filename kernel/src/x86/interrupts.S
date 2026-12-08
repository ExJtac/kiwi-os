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
    # A user task can enter with EFLAGS.AC set, which would suspend SMAP.
    # CLAC needs SMAP itself, so clear the flag in a way every CPU accepts.
    pushfq
    and qword ptr [rsp], -0x40001
    popfq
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

# Protection probes. Each arms kiwi_fixup, tries one access to the address in
# rdi, and returns 1 if the CPU allowed it. kiwi_dispatch resumes a refused
# access at the armed address, which returns 0.
.globl kiwi_probe_read
kiwi_probe_read:
    lea rax, [rip + 2f]
    mov [rip + kiwi_fixup], rax
    mov al, [rdi]
    mov eax, 1
    jmp 3f
2:
    xor eax, eax
3:
    mov qword ptr [rip + kiwi_fixup], 0
    ret

# The write stores the byte it just read, so a missing protection changes nothing.
.globl kiwi_probe_write
kiwi_probe_write:
    lea rax, [rip + 2f]
    mov [rip + kiwi_fixup], rax
    mov al, [rdi]
    mov [rdi], al
    mov eax, 1
    jmp 3f
2:
    xor eax, eax
3:
    mov qword ptr [rip + kiwi_fixup], 0
    ret

# The target holds a single RET. A refused call leaves its return address on
# the stack.
.globl kiwi_probe_execute
kiwi_probe_execute:
    lea rax, [rip + 2f]
    mov [rip + kiwi_fixup], rax
    call rdi
    mov eax, 1
    jmp 3f
2:
    add rsp, 8
    xor eax, eax
3:
    mov qword ptr [rip + kiwi_fixup], 0
    ret

# The stack in rdi is full: its lowest mapped address. One push crosses into
# the unmapped page below. The CPU cannot push a page-fault frame there, so
# it raises a double fault on the fault stack, and kiwi_dispatch resumes here.
.globl kiwi_probe_push
kiwi_probe_push:
    lea rax, [rip + 2f]
    mov [rip + kiwi_fixup], rax
    mov rdx, rsp
    mov rsp, rdi
    push rax
    mov rsp, rdx
    mov eax, 1
    jmp 3f
2:
    mov rsp, rdx
    xor eax, eax
3:
    mov qword ptr [rip + kiwi_fixup], 0
    ret

# Continue the kernel on a new stack: rdi is its top, rsi the entry point and
# rdx the entry's argument. The entry never returns.
.globl kiwi_enter
kiwi_enter:
    mov rsp, rdi
    xor ebp, ebp
    mov rdi, rdx
    call rsi
    ud2

.bss
.p2align 3
kiwi_resume_stack:
    .zero 8
.globl kiwi_fixup
kiwi_fixup:
    .zero 8
