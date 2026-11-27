/// Rutinas de runtime en ensamblador `.chasm` para `--target chpu`.
pub const CHPU_RUNTIME_ASM: &str = r#"
; ============================================================================
; Runtime ChPU (DMEM 256 KB: 0x0000_0000..0x0003_FFFF)
; MEM[0x0000_0000] = heap_ptr
; ============================================================================

; __chpu_alloc($a0 = size_bytes) -> $v0 = ptr (alineado a 4 bytes, inicializado a 0)
__chpu_alloc:
    SUMARLI $t0, $a0, 3
    LI $t1, -4
    YRL $t0, $t0, $t1
    CARGARL $v0, 0($r0)
    SUMARL $t1, $v0, $t0
    GUARDARL $t1, 0($r0)
    MOVERL $t2, $v0
__chpu_alloc_zero_loop:
    MENORL $t3, $t2, $t1
    TEDACUEN $t3, $r0, __chpu_alloc_done
    GUARDARL $r0, 0($t2)
    SUMARLI $t2, $t2, 4
    SALTARL __chpu_alloc_zero_loop
__chpu_alloc_done:
    TALUEGOLUCAS $ra

; __chpu_fp_mul($a0 = a_q16, $a1 = b_q16) -> $v0 = (a * b) >> 16
__chpu_fp_mul:
    MENORL $t2, $a0, $r0
    MENORL $t3, $a1, $r0
    XORL $t4, $t2, $t3
    MOVERL $t0, $a0
    TEDACUEN $t2, $r0, __fp_mul_ua_ok
    NEGARL $t0, $t0
__fp_mul_ua_ok:
    MOVERL $t1, $a1
    TEDACUEN $t3, $r0, __fp_mul_ub_ok
    NEGARL $t1, $t1
__fp_mul_ub_ok:
    DESPLDER $t2, $t0, 16
    YRLI $t3, $t0, 65535
    DESPLDER $t5, $t1, 16
    YRLI $t6, $t1, 65535
    MULTIRL $v0, $t2, $t5
    DESPLIZQ $v0, $v0, 16
    MULTIRL $t7, $t2, $t6
    SUMARL $v0, $v0, $t7
    MULTIRL $t7, $t3, $t5
    SUMARL $v0, $v0, $t7
    MULTIRL $t7, $t3, $t6
    DESPLDER $t7, $t7, 16
    SUMARL $v0, $v0, $t7
    TEDACUEN $t4, $r0, __fp_mul_done
    NEGARL $v0, $v0
__fp_mul_done:
    TALUEGOLUCAS $ra

; __chpu_fp_div($a0 = a_q16, $a1 = b_q16) -> $v0 = (a << 16) / b
__chpu_fp_div:
    SINORL $a1, $r0, __fp_div_nz
    LI $v0, 0
    TALUEGOLUCAS $ra
__fp_div_nz:
    MENORL $t2, $a0, $r0
    MENORL $t3, $a1, $r0
    XORL $t4, $t2, $t3
    MOVERL $t0, $a0
    TEDACUEN $t2, $r0, __fp_div_ua_ok
    NEGARL $t0, $t0
__fp_div_ua_ok:
    MOVERL $t1, $a1
    TEDACUEN $t3, $r0, __fp_div_ub_ok
    NEGARL $t1, $t1
__fp_div_ub_ok:
__fp_div_scale:
    DESPLDER $t2, $t1, 30
    TEDACUEN $t2, $r0, __fp_div_scaled
    DESPLDER $t0, $t0, 1
    DESPLDER $t1, $t1, 1
    SALTARL __fp_div_scale
__fp_div_scaled:
    MENORL $t2, $t0, $r0
    TEDACUEN $t2, $r0, __fp_div_ua_pos
    LI $t0, 2147483647
__fp_div_ua_pos:
    DIVIRL $t5, $t0, $t1
    MODURL $t6, $t0, $t1
    LI $t7, 0
    LI $t8, 16
__fp_div_loop:
    TEDACUEN $t8, $r0, __fp_div_loop_end
    DESPLIZQ $t6, $t6, 1
    DESPLIZQ $t7, $t7, 1
    MENORL $t2, $t6, $t1
    SINORL $t2, $r0, __fp_div_skip
    RESTARL $t6, $t6, $t1
    ORLI $t7, $t7, 1
__fp_div_skip:
    SUMARLI $t8, $t8, -1
    SALTARL __fp_div_loop
__fp_div_loop_end:
    DESPLIZQ $v0, $t5, 16
    ORL $v0, $v0, $t7
    TEDACUEN $t4, $r0, __fp_div_done
    NEGARL $v0, $v0
__fp_div_done:
    TALUEGOLUCAS $ra

; __chpu_list_new($a0 = init_cap) -> $v0 = list_ptr (+0: len, +4: cap, +8: data_ptr)
__chpu_list_new:
    SUMARLI $sp, $sp, -12
    GUARDARL $ra, 8($sp)
    GUARDARL $s0, 4($sp)
    GUARDARL $s1, 0($sp)
    MOVERL $s0, $a0
    LI $t0, 4
    MENORL $t1, $s0, $t0
    TEDACUEN $t1, $r0, __list_new_cap_ok
    MOVERL $s0, $t0
__list_new_cap_ok:
    LI $a0, 12
    ALATAQUERL __chpu_alloc
    MOVERL $s1, $v0
    DESPLIZQ $a0, $s0, 2
    ALATAQUERL __chpu_alloc
    GUARDARL $r0, 0($s1)
    GUARDARL $s0, 4($s1)
    GUARDARL $v0, 8($s1)
    MOVERL $v0, $s1
    CARGARL $s1, 0($sp)
    CARGARL $s0, 4($sp)
    CARGARL $ra, 8($sp)
    SUMARLI $sp, $sp, 12
    TALUEGOLUCAS $ra

; __chpu_list_push($a0 = list, $a1 = val)
__chpu_list_push:
    SUMARLI $sp, $sp, -20
    GUARDARL $ra, 16($sp)
    GUARDARL $s0, 12($sp)
    GUARDARL $s1, 8($sp)
    GUARDARL $s2, 4($sp)
    GUARDARL $s3, 0($sp)
    MOVERL $s0, $a0
    MOVERL $s1, $a1
    CARGARL $s2, 0($s0)
    CARGARL $s3, 4($s0)
    SINORL $s2, $s3, __list_push_store
    SINORL $s3, $r0, __list_push_double
    LI $s3, 4
    SALTARL __list_push_alloc
__list_push_double:
    DESPLIZQ $s3, $s3, 1
__list_push_alloc:
    DESPLIZQ $a0, $s3, 2
    ALATAQUERL __chpu_alloc
    CARGARL $t0, 8($s0)
    MOVERL $t1, $v0
    LI $t2, 0
__list_push_copy:
    MENORL $t3, $t2, $s2
    TEDACUEN $t3, $r0, __list_push_copied
    CARGARL $t4, 0($t0)
    GUARDARL $t4, 0($t1)
    SUMARLI $t0, $t0, 4
    SUMARLI $t1, $t1, 4
    SUMARLI $t2, $t2, 1
    SALTARL __list_push_copy
__list_push_copied:
    GUARDARL $s3, 4($s0)
    GUARDARL $v0, 8($s0)
__list_push_store:
    CARGARL $t0, 8($s0)
    DESPLIZQ $t1, $s2, 2
    SUMARL $t0, $t0, $t1
    GUARDARL $s1, 0($t0)
    SUMARLI $s2, $s2, 1
    GUARDARL $s2, 0($s0)
    CARGARL $s3, 0($sp)
    CARGARL $s2, 4($sp)
    CARGARL $s1, 8($sp)
    CARGARL $s0, 12($sp)
    CARGARL $ra, 16($sp)
    SUMARLI $sp, $sp, 20
    TALUEGOLUCAS $ra

; __chpu_list_pop($a0 = list) -> $v0 = val
__chpu_list_pop:
    CARGARL $t0, 0($a0)
    SINORL $t0, $r0, __list_pop_nonempty
    LI $v0, 0
    TALUEGOLUCAS $ra
__list_pop_nonempty:
    SUMARLI $t0, $t0, -1
    GUARDARL $t0, 0($a0)
    CARGARL $t1, 8($a0)
    DESPLIZQ $t0, $t0, 2
    SUMARL $t1, $t1, $t0
    CARGARL $v0, 0($t1)
    TALUEGOLUCAS $ra

; __chpu_str_eq($a0 = s1, $a1 = s2) -> $v0 = 0|1
__chpu_str_eq:
    TEDACUEN $a0, $a1, __str_eq_true
    TEDACUEN $a0, $r0, __str_eq_false
    TEDACUEN $a1, $r0, __str_eq_false
    CARGARL $t0, 0($a0)
    CARGARL $t1, 0($a1)
    SINORL $t0, $t1, __str_eq_false
    SUMARLI $t2, $a0, 4
    SUMARLI $t3, $a1, 4
__str_eq_loop:
    TEDACUEN $t0, $r0, __str_eq_true
    CARGARL $t4, 0($t2)
    CARGARL $t5, 0($t3)
    SINORL $t4, $t5, __str_eq_false
    SUMARLI $t2, $t2, 4
    SUMARLI $t3, $t3, 4
    SUMARLI $t0, $t0, -1
    SALTARL __str_eq_loop
__str_eq_true:
    LI $v0, 1
    TALUEGOLUCAS $ra
__str_eq_false:
    LI $v0, 0
    TALUEGOLUCAS $ra

; __chpu_str_concat($a0 = s1, $a1 = s2) -> $v0 = new_str
__chpu_str_concat:
    SUMARLI $sp, $sp, -20
    GUARDARL $ra, 16($sp)
    GUARDARL $s0, 12($sp)
    GUARDARL $s1, 8($sp)
    GUARDARL $s2, 4($sp)
    GUARDARL $s3, 0($sp)
    MOVERL $s0, $a0
    MOVERL $s1, $a1
    CARGARL $s2, 0($s0)
    CARGARL $s3, 0($s1)
    SUMARL $t0, $s2, $s3
    SUMARLI $a0, $t0, 1
    DESPLIZQ $a0, $a0, 2
    ALATAQUERL __chpu_alloc
    SUMARL $t0, $s2, $s3
    GUARDARL $t0, 0($v0)
    SUMARLI $t1, $v0, 4
    SUMARLI $t2, $s0, 4
    MOVERL $t3, $s2
__str_cat_l1:
    TEDACUEN $t3, $r0, __str_cat_l1_done
    CARGARL $t4, 0($t2)
    GUARDARL $t4, 0($t1)
    SUMARLI $t2, $t2, 4
    SUMARLI $t1, $t1, 4
    SUMARLI $t3, $t3, -1
    SALTARL __str_cat_l1
__str_cat_l1_done:
    SUMARLI $t2, $s1, 4
    MOVERL $t3, $s3
__str_cat_l2:
    TEDACUEN $t3, $r0, __str_cat_done
    CARGARL $t4, 0($t2)
    GUARDARL $t4, 0($t1)
    SUMARLI $t2, $t2, 4
    SUMARLI $t1, $t1, 4
    SUMARLI $t3, $t3, -1
    SALTARL __str_cat_l2
__str_cat_done:
    CARGARL $s3, 0($sp)
    CARGARL $s2, 4($sp)
    CARGARL $s1, 8($sp)
    CARGARL $s0, 12($sp)
    CARGARL $ra, 16($sp)
    SUMARLI $sp, $sp, 20
    TALUEGOLUCAS $ra

; __chpu_str_contains($a0 = text, $a1 = sub) -> $v0 = 0|1
__chpu_str_contains:
    CARGARL $t0, 0($a0)
    CARGARL $t1, 0($a1)
    TEDACUEN $t1, $r0, __str_contains_true
    MENORL $t2, $t0, $t1
    SINORL $t2, $r0, __str_contains_false
    RESTARL $t2, $t0, $t1
    SUMARLI $t2, $t2, 1
    LI $t3, 0
__str_contains_outer:
    MENORL $t4, $t3, $t2
    TEDACUEN $t4, $r0, __str_contains_false
    DESPLIZQ $t4, $t3, 2
    SUMARL $t4, $a0, $t4
    SUMARLI $t4, $t4, 4
    SUMARLI $t5, $a1, 4
    MOVERL $t6, $t1
__str_contains_inner:
    TEDACUEN $t6, $r0, __str_contains_true
    CARGARL $t7, 0($t4)
    CARGARL $t8, 0($t5)
    SINORL $t7, $t8, __str_contains_next
    SUMARLI $t4, $t4, 4
    SUMARLI $t5, $t5, 4
    SUMARLI $t6, $t6, -1
    SALTARL __str_contains_inner
__str_contains_next:
    SUMARLI $t3, $t3, 1
    SALTARL __str_contains_outer
__str_contains_true:
    LI $v0, 1
    TALUEGOLUCAS $ra
__str_contains_false:
    LI $v0, 0
    TALUEGOLUCAS $ra

; __chpu_int_to_str($a0 = n) -> $v0 = str
__chpu_int_to_str:
    SUMARLI $sp, $sp, -20
    GUARDARL $ra, 16($sp)
    GUARDARL $s0, 12($sp)
    GUARDARL $s1, 8($sp)
    GUARDARL $s2, 4($sp)
    GUARDARL $s3, 0($sp)
    SINORL $a0, $r0, __int_to_str_nz
    LI $a0, 8
    ALATAQUERL __chpu_alloc
    LI $t0, 1
    GUARDARL $t0, 0($v0)
    LI $t0, 48
    GUARDARL $t0, 4($v0)
    SALTARL __int_to_str_ret
__int_to_str_nz:
    LI $t0, -2147483648
    SINORL $a0, $t0, __int_to_str_not_min
    LI $t1, 56
    SUMARLI $sp, $sp, -4
    GUARDARL $t1, 0($sp)
    LI $s0, 214748364
    LI $s1, 1
    LI $s2, 1
    SALTARL __int_to_str_digits
__int_to_str_not_min:
    MENORL $s1, $a0, $r0
    MOVERL $s0, $a0
    TEDACUEN $s1, $r0, __int_to_str_pos
    NEGARL $s0, $s0
__int_to_str_pos:
    LI $s2, 0
__int_to_str_digits:
    TEDACUEN $s0, $r0, __int_to_str_alloc
    LI $t0, 10
    MODURL $t1, $s0, $t0
    DIVIRL $s0, $s0, $t0
    SUMARLI $t1, $t1, 48
    SUMARLI $sp, $sp, -4
    GUARDARL $t1, 0($sp)
    SUMARLI $s2, $s2, 1
    SALTARL __int_to_str_digits
__int_to_str_alloc:
    SUMARL $s3, $s2, $s1
    SUMARLI $a0, $s3, 1
    DESPLIZQ $a0, $a0, 2
    ALATAQUERL __chpu_alloc
    GUARDARL $s3, 0($v0)
    SUMARLI $t0, $v0, 4
    TEDACUEN $s1, $r0, __int_to_str_pop
    LI $t1, 45
    GUARDARL $t1, 0($t0)
    SUMARLI $t0, $t0, 4
__int_to_str_pop:
    TEDACUEN $s2, $r0, __int_to_str_ret
    CARGARL $t1, 0($sp)
    SUMARLI $sp, $sp, 4
    GUARDARL $t1, 0($t0)
    SUMARLI $t0, $t0, 4
    SUMARLI $s2, $s2, -1
    SALTARL __int_to_str_pop
__int_to_str_ret:
    CARGARL $s3, 0($sp)
    CARGARL $s2, 4($sp)
    CARGARL $s1, 8($sp)
    CARGARL $s0, 12($sp)
    CARGARL $ra, 16($sp)
    SUMARLI $sp, $sp, 20
    TALUEGOLUCAS $ra

; __chpu_fp_to_str($a0 = q16) -> $v0 = str
__chpu_fp_to_str:
    SUMARLI $sp, $sp, -24
    GUARDARL $ra, 20($sp)
    GUARDARL $s0, 16($sp)
    GUARDARL $s1, 12($sp)
    GUARDARL $s2, 8($sp)
    GUARDARL $s3, 4($sp)
    GUARDARL $s4, 0($sp)
    MENORL $s0, $a0, $r0
    LI $t0, -2147483648
    SINORL $a0, $t0, __fp_to_str_not_min
    LI $s1, 32768
    LI $s2, 0
    SALTARL __fp_to_str_fmt
__fp_to_str_not_min:
    MOVERL $t0, $a0
    TEDACUEN $s0, $r0, __fp_to_str_pos
    NEGARL $t0, $t0
__fp_to_str_pos:
    DESPLDER $s1, $t0, 16
    YRLI $t1, $t0, 65535
    LI $t2, 100
    MULTIRL $t1, $t1, $t2
    LI $t2, 32768
    SUMARL $t1, $t1, $t2
    DESPLDER $s2, $t1, 16
    LI $t2, 100
    MENORL $t3, $s2, $t2
    SINORL $t3, $r0, __fp_to_str_fmt
    SUMARLI $s1, $s1, 1
    RESTARL $s2, $s2, $t2
__fp_to_str_fmt:
    MOVERL $a0, $s1
    ALATAQUERL __chpu_int_to_str
    MOVERL $s3, $v0
    LI $a0, 16
    ALATAQUERL __chpu_alloc
    MOVERL $s4, $v0
    LI $t0, 3
    GUARDARL $t0, 0($s4)
    LI $t0, 46
    GUARDARL $t0, 4($s4)
    LI $t0, 10
    DIVIRL $t1, $s2, $t0
    MODURL $t2, $s2, $t0
    SUMARLI $t1, $t1, 48
    SUMARLI $t2, $t2, 48
    GUARDARL $t1, 8($s4)
    GUARDARL $t2, 12($s4)
    MOVERL $a0, $s3
    MOVERL $a1, $s4
    ALATAQUERL __chpu_str_concat
    TEDACUEN $s0, $r0, __fp_to_str_done
    ORL $t0, $s1, $s2
    TEDACUEN $t0, $r0, __fp_to_str_done
    MOVERL $s3, $v0
    LI $a0, 8
    ALATAQUERL __chpu_alloc
    LI $t0, 1
    GUARDARL $t0, 0($v0)
    LI $t0, 45
    GUARDARL $t0, 4($v0)
    MOVERL $a0, $v0
    MOVERL $a1, $s3
    ALATAQUERL __chpu_str_concat
__fp_to_str_done:
    CARGARL $s4, 0($sp)
    CARGARL $s3, 4($sp)
    CARGARL $s2, 8($sp)
    CARGARL $s1, 12($sp)
    CARGARL $s0, 16($sp)
    CARGARL $ra, 20($sp)
    SUMARLI $sp, $sp, 24
    TALUEGOLUCAS $ra

; __chpu_print_str($a0 = str_ptr)
__chpu_print_str:
    CARGARL $t0, 0($a0)
    SUMARLI $t1, $a0, 4
__print_str_loop:
    TEDACUEN $t0, $r0, __print_str_nl
    CARGARL $t2, 0($t1)
    JARLC $t2
    SUMARLI $t1, $t1, 4
    SUMARLI $t0, $t0, -1
    SALTARL __print_str_loop
__print_str_nl:
    LI $t2, 10
    JARLC $t2
    TALUEGOLUCAS $ra

; __chpu_map_new($a0 = init_cap) -> $v0 = map_ptr (+0: len, +4: cap, +8: entries_ptr)
__chpu_map_new:
    SUMARLI $sp, $sp, -12
    GUARDARL $ra, 8($sp)
    GUARDARL $s0, 4($sp)
    GUARDARL $s1, 0($sp)
    MOVERL $s0, $a0
    LI $t0, 8
    MENORL $t1, $s0, $t0
    TEDACUEN $t1, $r0, __map_new_cap_ok
    MOVERL $s0, $t0
__map_new_cap_ok:
    LI $a0, 12
    ALATAQUERL __chpu_alloc
    MOVERL $s1, $v0
    DESPLIZQ $a0, $s0, 3
    ALATAQUERL __chpu_alloc
    GUARDARL $r0, 0($s1)
    GUARDARL $s0, 4($s1)
    GUARDARL $v0, 8($s1)
    MOVERL $v0, $s1
    CARGARL $s1, 0($sp)
    CARGARL $s0, 4($sp)
    CARGARL $ra, 8($sp)
    SUMARLI $sp, $sp, 12
    TALUEGOLUCAS $ra

; __chpu_map_find($a0 = map, $a1 = key, $a2 = is_str_key) -> $v0 = idx or -1
__chpu_map_find:
    SUMARLI $sp, $sp, -28
    GUARDARL $ra, 24($sp)
    GUARDARL $s0, 20($sp)
    GUARDARL $s1, 16($sp)
    GUARDARL $s2, 12($sp)
    GUARDARL $s3, 8($sp)
    GUARDARL $s4, 4($sp)
    GUARDARL $s5, 0($sp)
    MOVERL $s0, $a0
    MOVERL $s1, $a1
    MOVERL $s2, $a2
    CARGARL $s3, 0($s0)
    CARGARL $s4, 8($s0)
    LI $s5, 0
__map_find_loop:
    MENORL $t0, $s5, $s3
    TEDACUEN $t0, $r0, __map_find_not_found
    DESPLIZQ $t0, $s5, 3
    SUMARL $t0, $s4, $t0
    CARGARL $t1, 0($t0)
    SINORL $s2, $r0, __map_find_str
    TEDACUEN $t1, $s1, __map_find_found
    SALTARL __map_find_next
__map_find_str:
    MOVERL $a0, $t1
    MOVERL $a1, $s1
    ALATAQUERL __chpu_str_eq
    SINORL $v0, $r0, __map_find_found
__map_find_next:
    SUMARLI $s5, $s5, 1
    SALTARL __map_find_loop
__map_find_not_found:
    LI $v0, -1
    SALTARL __map_find_ret
__map_find_found:
    MOVERL $v0, $s5
__map_find_ret:
    CARGARL $s5, 0($sp)
    CARGARL $s4, 4($sp)
    CARGARL $s3, 8($sp)
    CARGARL $s2, 12($sp)
    CARGARL $s1, 16($sp)
    CARGARL $s0, 20($sp)
    CARGARL $ra, 24($sp)
    SUMARLI $sp, $sp, 28
    TALUEGOLUCAS $ra

; __chpu_map_has($a0 = map, $a1 = key, $a2 = is_str_key) -> $v0 = 0|1
__chpu_map_has:
    SUMARLI $sp, $sp, -4
    GUARDARL $ra, 0($sp)
    ALATAQUERL __chpu_map_find
    MENORL $t0, $v0, $r0
    LI $t1, 1
    RESTARL $v0, $t1, $t0
    CARGARL $ra, 0($sp)
    SUMARLI $sp, $sp, 4
    TALUEGOLUCAS $ra

; __chpu_map_get($a0 = map, $a1 = key, $a2 = is_str_key) -> $v0 = val or 0
__chpu_map_get:
    SUMARLI $sp, $sp, -8
    GUARDARL $ra, 4($sp)
    GUARDARL $s0, 0($sp)
    MOVERL $s0, $a0
    ALATAQUERL __chpu_map_find
    MENORL $t0, $v0, $r0
    TEDACUEN $t0, $r0, __map_get_hit
    LI $v0, 0
    SALTARL __map_get_ret
__map_get_hit:
    CARGARL $t0, 8($s0)
    DESPLIZQ $t1, $v0, 3
    SUMARL $t0, $t0, $t1
    CARGARL $v0, 4($t0)
__map_get_ret:
    CARGARL $s0, 0($sp)
    CARGARL $ra, 4($sp)
    SUMARLI $sp, $sp, 8
    TALUEGOLUCAS $ra

; __chpu_map_set($a0 = map, $a1 = key, $a2 = val, $a3 = is_str_key)
__chpu_map_set:
    SUMARLI $sp, $sp, -20
    GUARDARL $ra, 16($sp)
    GUARDARL $s0, 12($sp)
    GUARDARL $s1, 8($sp)
    GUARDARL $s2, 4($sp)
    GUARDARL $s3, 0($sp)
    MOVERL $s0, $a0
    MOVERL $s1, $a1
    MOVERL $s2, $a2
    MOVERL $s3, $a3
    MOVERL $a2, $s3
    ALATAQUERL __chpu_map_find
    MENORL $t0, $v0, $r0
    SINORL $t0, $r0, __map_set_insert
    CARGARL $t0, 8($s0)
    DESPLIZQ $t1, $v0, 3
    SUMARL $t0, $t0, $t1
    GUARDARL $s2, 4($t0)
    SALTARL __map_set_ret
__map_set_insert:
    CARGARL $t0, 0($s0)
    CARGARL $t1, 4($s0)
    SINORL $t0, $t1, __map_set_write
    SINORL $t1, $r0, __map_set_double
    LI $t1, 8
    SALTARL __map_set_alloc
__map_set_double:
    DESPLIZQ $t1, $t1, 1
__map_set_alloc:
    SUMARLI $sp, $sp, -4
    GUARDARL $t1, 0($sp)
    DESPLIZQ $a0, $t1, 3
    ALATAQUERL __chpu_alloc
    CARGARL $t1, 0($sp)
    SUMARLI $sp, $sp, 4
    CARGARL $t2, 0($s0)
    DESPLIZQ $t2, $t2, 1
    CARGARL $t3, 8($s0)
    MOVERL $t4, $v0
    LI $t5, 0
__map_set_copy:
    MENORL $t6, $t5, $t2
    TEDACUEN $t6, $r0, __map_set_copied
    CARGARL $t7, 0($t3)
    GUARDARL $t7, 0($t4)
    SUMARLI $t3, $t3, 4
    SUMARLI $t4, $t4, 4
    SUMARLI $t5, $t5, 1
    SALTARL __map_set_copy
__map_set_copied:
    GUARDARL $t1, 4($s0)
    GUARDARL $v0, 8($s0)
__map_set_write:
    CARGARL $t0, 0($s0)
    CARGARL $t1, 8($s0)
    DESPLIZQ $t2, $t0, 3
    SUMARL $t1, $t1, $t2
    GUARDARL $s1, 0($t1)
    GUARDARL $s2, 4($t1)
    SUMARLI $t0, $t0, 1
    GUARDARL $t0, 0($s0)
__map_set_ret:
    CARGARL $s3, 0($sp)
    CARGARL $s2, 4($sp)
    CARGARL $s1, 8($sp)
    CARGARL $s0, 12($sp)
    CARGARL $ra, 16($sp)
    SUMARLI $sp, $sp, 20
    TALUEGOLUCAS $ra

; __chpu_map_remove($a0 = map, $a1 = key, $a2 = is_str_key)
__chpu_map_remove:
    SUMARLI $sp, $sp, -8
    GUARDARL $ra, 4($sp)
    GUARDARL $s0, 0($sp)
    MOVERL $s0, $a0
    ALATAQUERL __chpu_map_find
    MENORL $t0, $v0, $r0
    SINORL $t0, $r0, __map_rem_ret
    CARGARL $t0, 0($s0)
    SUMARLI $t0, $t0, -1
    GUARDARL $t0, 0($s0)
    CARGARL $t1, 8($s0)
    MOVERL $t2, $v0
__map_rem_shift:
    MENORL $t3, $t2, $t0
    TEDACUEN $t3, $r0, __map_rem_ret
    DESPLIZQ $t4, $t2, 3
    SUMARL $t4, $t1, $t4
    CARGARL $t5, 8($t4)
    CARGARL $t6, 12($t4)
    GUARDARL $t5, 0($t4)
    GUARDARL $t6, 4($t4)
    SUMARLI $t2, $t2, 1
    SALTARL __map_rem_shift
__map_rem_ret:
    CARGARL $s0, 0($sp)
    CARGARL $ra, 4($sp)
    SUMARLI $sp, $sp, 8
    TALUEGOLUCAS $ra

; __chpu_map_keys($a0 = map) -> $v0 = list_of_keys
__chpu_map_keys:
    SUMARLI $sp, $sp, -20
    GUARDARL $ra, 16($sp)
    GUARDARL $s0, 12($sp)
    GUARDARL $s1, 8($sp)
    GUARDARL $s2, 4($sp)
    GUARDARL $s3, 0($sp)
    MOVERL $s0, $a0
    CARGARL $s1, 0($s0)
    MOVERL $a0, $s1
    ALATAQUERL __chpu_list_new
    MOVERL $s2, $v0
    LI $s3, 0
__map_keys_loop:
    MENORL $t0, $s3, $s1
    TEDACUEN $t0, $r0, __map_keys_ret
    CARGARL $t0, 8($s0)
    DESPLIZQ $t1, $s3, 3
    SUMARL $t0, $t0, $t1
    CARGARL $a1, 0($t0)
    MOVERL $a0, $s2
    ALATAQUERL __chpu_list_push
    SUMARLI $s3, $s3, 1
    SALTARL __map_keys_loop
__map_keys_ret:
    MOVERL $v0, $s2
    CARGARL $s3, 0($sp)
    CARGARL $s2, 4($sp)
    CARGARL $s1, 8($sp)
    CARGARL $s0, 12($sp)
    CARGARL $ra, 16($sp)
    SUMARLI $sp, $sp, 20
    TALUEGOLUCAS $ra
"#;
