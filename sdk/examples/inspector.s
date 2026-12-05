# Kiwi ABI 1 example. Read one approved file and report its word count.
# Assemble as x86-64 Intel syntax. The image must be position independent.
.text
.globl kiwi_inspector, kiwi_inspector_end
kiwi_inspector:
    xor edi, edi
    mov eax, 17
    int 0x80
    cmp rax, -1
    jne 6f
    mov edi, 1
    mov eax, 16
    int 0x80
    cmp rax, -1
    je 5f
    mov rbx, rax
    xor rdi, rdi
    xor r8d, r8d
    xor r9d, r9d
1:
    cmp rdi, rbx
    jae 3f
    mov eax, 17
    int 0x80
    cmp al, 32
    jbe 2f
    xor r10d, r10d
    test r9d, r9d
    setne r10b
    xor r10d, 1
    add r8d, r10d
    mov r9d, 1
    jmp 4f
2:
    xor r9d, r9d
4:
    inc rdi
    jmp 1b
3:
    mov edi, r8d
    mov eax, 18
    int 0x80
    xor edi, edi
    jmp 7f
5:
    mov edi, 1
    jmp 7f
6:
    mov edi, 2
7:
    mov eax, 3
    int 0x80
    ud2
kiwi_inspector_end:
