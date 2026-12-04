define zeroext i1 @_RNCINvNvNtNtNtNtCslWxY2MhVcag_4core4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1e_25op_window_message_pendingNtB2i_25op_window_message_pending4call0E0B1g_(ptr align 8 %_1, ptr align 8 %x) unnamed_addr #1 !dbg !1074728 {
start:
  %x.dbg.spill = alloca [8 x i8], align 8
  %_2.dbg.spill = alloca [0 x i8], align 1
  %_1.dbg.spill = alloca [8 x i8], align 8
  %_0 = alloca [1 x i8], align 1
  store ptr %_1, ptr %_1.dbg.spill, align 8
    #dbg_declare(ptr %_1.dbg.spill, !1074733, !DIExpression(DW_OP_deref), !1074735)
    #dbg_declare(ptr %_2.dbg.spill, !1074734, !DIExpression(), !1074736)
  store ptr %x, ptr %x.dbg.spill, align 8
    #dbg_declare(ptr %x.dbg.spill, !1074732, !DIExpression(), !1074737)
; call <turbo_surf_render::runtime::op_window_message_pending::op_window_message_pending>::call::{closure#0}
  %_4 = call zeroext i1 @_RNCNvMs0_NvNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime25op_window_message_pendingNtB7_25op_window_message_pending4call0Bb_(ptr align 8 %_1, ptr align 8 %x) #34, !dbg !1074738
  br i1 %_4, label %bb2, label %bb3, !dbg !1074738

bb3:                                              ; preds = %start
  %pgocount = load i64, ptr @__profc__RNCINvNvNtNtNtNtCslWxY2MhVcag_4core4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1e_25op_window_message_pendingNtB2i_25op_window_message_pending4call0E0B1g_, align 8, !dbg !1074739
  %0 = add i64 %pgocount, 1, !dbg !1074739
  store i64 %0, ptr @__profc__RNCINvNvNtNtNtNtCslWxY2MhVcag_4core4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1e_25op_window_message_pendingNtB2i_25op_window_message_pending4call0E0B1g_, align 8, !dbg !1074739
  store i8 0, ptr %_0, align 1, !dbg !1074739
  br label %bb4, !dbg !1074740

bb2:                                              ; preds = %start
  %pgocount1 = load i64, ptr getelementptr inbounds ([2 x i64], ptr @__profc__RNCINvNvNtNtNtNtCslWxY2MhVcag_4core4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1e_25op_window_message_pendingNtB2i_25op_window_message_pending4call0E0B1g_, i32 0, i32 1), align 8, !dbg !1074741
  %1 = add i64 %pgocount1, 1, !dbg !1074741
  store i64 %1, ptr getelementptr inbounds ([2 x i64], ptr @__profc__RNCINvNvNtNtNtNtCslWxY2MhVcag_4core4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1e_25op_window_message_pendingNtB2i_25op_window_message_pending4call0E0B1g_, i32 0, i32 1), align 8, !dbg !1074741
  store i8 1, ptr %_0, align 1, !dbg !1074741
  br label %bb4, !dbg !1074740

bb4:                                              ; preds = %bb2, %bb3
  %2 = load i8, ptr %_0, align 1, !dbg !1074742
  %3 = trunc nuw i8 %2 to i1, !dbg !1074742
  ret i1 %3, !dbg !1074742
}

define internal zeroext i1 @_RNCNvMs0_NvNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime25op_window_message_pendingNtB7_25op_window_message_pending4call0Bb_(ptr align 8 %_1, ptr align 8 %message) unnamed_addr #1 personality ptr @rust_eh_personality !dbg !1105598 {
start:
  %self.dbg.spill.i27 = alloca [8 x i8], align 8
  %0 = alloca [8 x i8], align 8
  %ptr.dbg.spill.i21 = alloca [8 x i8], align 8
  %_0.i22 = alloca [8 x i8], align 8
  %val.i = alloca [8 x i8], align 8
  %1 = alloca [8 x i8], align 8
  %self.i = alloca [8 x i8], align 8
  %2 = alloca [8 x i8], align 8
  %ptr.dbg.spill.i = alloca [8 x i8], align 8
  %3 = alloca [16 x i8], align 8
  %_f.dbg.spill.i = alloca [8 x i8], align 8
  %self.dbg.spill.i = alloca [8 x i8], align 8
  %_16.i = alloca [1 x i8], align 1
  %data.i1 = alloca [16 x i8], align 8
  %_0.i2 = alloca [8 x i8], align 8
  %4 = alloca [8 x i8], align 8
  %5 = alloca [8 x i8], align 8
  %6 = alloca [8 x i8], align 8
  %host.dbg.spill.i = alloca [16 x i8], align 8
  %7 = alloca [16 x i8], align 8
  %scope.dbg.spill.i = alloca [8 x i8], align 8
  %_9.i = alloca [8 x i8], align 8
  %_5.i = alloca [24 x i8], align 8
  %data.i = alloca [8 x i8], align 8
  %_0.i = alloca [8 x i8], align 8
  %handle.i = alloca [8 x i8], align 8
  %8 = alloca [8 x i8], align 8
  %message.dbg.spill = alloca [8 x i8], align 8
  %_1.dbg.spill = alloca [8 x i8], align 8
  %_4 = alloca [8 x i8], align 8
  %pgocount = load i64, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNCNvMs0_NvNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime25op_window_message_pendingNtB7_25op_window_message_pending4call0Bb_, align 8
  %9 = add i64 %pgocount, 1
  store i64 %9, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNCNvMs0_NvNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime25op_window_message_pendingNtB7_25op_window_message_pending4call0Bb_, align 8
  store ptr %_1, ptr %_1.dbg.spill, align 8
    #dbg_declare(ptr %_1.dbg.spill, !1105604, !DIExpression(DW_OP_deref, DW_OP_deref), !1105606)
    #dbg_declare(ptr %_1.dbg.spill, !1105605, !DIExpression(DW_OP_deref, DW_OP_plus_uconst, 8, DW_OP_deref), !1105607)
  store ptr %message, ptr %message.dbg.spill, align 8
    #dbg_declare(ptr %message.dbg.spill, !1105603, !DIExpression(), !1105608)
  %_7 = load ptr, ptr %_1, align 8, !dbg !1105609
; call <v8::scope::PinnedRef<v8::scope::HandleScope> as core::ops::deref::Deref>::deref
  %_5 = call align 8 ptr @_RNvXs1i_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefNtB6_11HandleScopeENtNtNtCslWxY2MhVcag_4core3ops5deref5Deref5deref(ptr align 8 %_7), !dbg !1105609
  %_6 = getelementptr inbounds i8, ptr %message, i64 80, !dbg !1105610
  %pgocount.i = load i64, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 3), align 8
  %10 = add i64 %pgocount.i, 1
  store i64 %10, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 3), align 8
  store ptr %_6, ptr %handle.i, align 8
  store ptr %_5, ptr %scope.dbg.spill.i, align 8
    #dbg_declare(ptr %scope.dbg.spill.i, !1105611, !DIExpression(), !1105623)
    #dbg_declare(ptr %handle.i, !1105619, !DIExpression(), !1105625)
    #dbg_declare(ptr %data.i, !1105620, !DIExpression(), !1105626)
; invoke <&v8::handle::Global<v8::data::Context> as v8::handle::Handle>::get_handle_info
  invoke void @_RNvXse_NtCs31d9CaYbTGN_2v86handleRINtB5_6GlobalNtNtB7_4data7ContextENtB5_6Handle15get_handle_infoB7_(ptr sret([24 x i8]) align 8 %_5.i, ptr align 8 %handle.i)
          to label %bb1.i unwind label %cleanup.i, !dbg !1105627

cleanup.i:                                        ; preds = %_3.i.noexc, %bb1.i, %bb2.i18, %bb2.i, %start
  %11 = landingpad { ptr, i32 }
          cleanup
  br label %cleanup.i.body

cleanup.i.body:                                   ; preds = %bb7.i, %cleanup.i
  %eh.lpad-body = phi { ptr, i32 } [ %11, %cleanup.i ], [ %51, %bb7.i ]
  %pgocount1.i = load i64, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 5), align 8
  %12 = add i64 %pgocount1.i, 1
  store i64 %12, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 5), align 8
  %13 = extractvalue { ptr, i32 } %eh.lpad-body, 0
  %14 = extractvalue { ptr, i32 } %eh.lpad-body, 1
  store ptr %13, ptr %7, align 8
  %15 = getelementptr inbounds i8, ptr %7, i64 8
  store i32 %14, ptr %15, align 8
  %16 = load ptr, ptr %7, align 8, !dbg !1105628
  %17 = getelementptr inbounds i8, ptr %7, i64 8, !dbg !1105628
  %18 = load i32, ptr %17, align 8, !dbg !1105628
  %19 = insertvalue { ptr, i32 } poison, ptr %16, 0, !dbg !1105628
  %20 = insertvalue { ptr, i32 } %19, i32 %18, 1, !dbg !1105628
  resume { ptr, i32 } %20, !dbg !1105628

bb1.i:                                            ; preds = %start
  %pgocount2.i = load i64, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 4), align 8, !dbg !1105629
  %21 = add i64 %pgocount2.i, 1, !dbg !1105629
  store i64 %21, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 4), align 8, !dbg !1105629
  %22 = getelementptr inbounds i8, ptr %_5.i, i64 16, !dbg !1105629
  %23 = load ptr, ptr %22, align 8, !dbg !1105629
  store ptr %23, ptr %data.i, align 8, !dbg !1105629
  %host.0.i = load i64, ptr %_5.i, align 8, !dbg !1105630
  %24 = getelementptr inbounds i8, ptr %_5.i, i64 8, !dbg !1105630
  %host.1.i = load ptr, ptr %24, align 8, !dbg !1105630
  store i64 %host.0.i, ptr %host.dbg.spill.i, align 8, !dbg !1105630
  %25 = getelementptr inbounds i8, ptr %host.dbg.spill.i, i64 8, !dbg !1105630
  store ptr %host.1.i, ptr %25, align 8, !dbg !1105630
    #dbg_declare(ptr %host.dbg.spill.i, !1105622, !DIExpression(), !1105631)
  %pgocount.i28 = load i64, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvXs1k_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEENtNtNtCslWxY2MhVcag_4core3ops5deref5Deref5deref, align 8
  %26 = add i64 %pgocount.i28, 1
  store i64 %26, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvXs1k_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEENtNtNtCslWxY2MhVcag_4core3ops5deref5Deref5deref, align 8
  store ptr %_5, ptr %self.dbg.spill.i27, align 8
    #dbg_declare(ptr %self.dbg.spill.i27, !195063, !DIExpression(), !1105632)
; invoke <core::pin::Pin<&mut v8::scope::HandleScope<()>> as core::ops::deref::Deref>::deref
  %_3.i31 = invoke align 8 ptr @_RNvXsb_NtCslWxY2MhVcag_4core3pinINtB5_3PinQINtNtCs31d9CaYbTGN_2v85scope11HandleScopeuEENtNtNtB7_3ops5deref5Deref5derefBK_(ptr align 8 %_5)
          to label %_3.i.noexc unwind label %cleanup.i, !dbg !1105634

_3.i.noexc:                                       ; preds = %bb1.i
  %_2.i29 = getelementptr inbounds i8, ptr %_3.i31, i64 24, !dbg !1105635
; invoke <v8::isolate::Isolate>::from_raw_ref
  %_0.i3032 = invoke align 8 ptr @_RNvMs1_NtCs31d9CaYbTGN_2v87isolateNtB5_7Isolate12from_raw_refCsdwJ6mDvkYzr_17turbo_surf_render(ptr align 8 %_2.i29) #34
          to label %_RNvXs1k_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEENtNtNtCslWxY2MhVcag_4core3ops5deref5Deref5deref.exit unwind label %cleanup.i, !dbg !1105636

_RNvXs1k_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEENtNtNtCslWxY2MhVcag_4core3ops5deref5Deref5deref.exit: ; preds = %_3.i.noexc
  br label %bb2.i, !dbg !1105637

bb2.i:                                            ; preds = %_RNvXs1k_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEENtNtNtCslWxY2MhVcag_4core3ops5deref5Deref5deref.exit
  %pgocount3.i = load i64, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, align 8, !dbg !1105638
  %27 = add i64 %pgocount3.i, 1, !dbg !1105638
  store i64 %27, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, align 8, !dbg !1105638
; invoke <v8::handle::HandleHost>::assert_match_isolate
  invoke void @_RNvMsr_NtCs31d9CaYbTGN_2v86handleNtB5_10HandleHost20assert_match_isolate(i64 %host.0.i, ptr %host.1.i, ptr align 8 %_0.i3032)
          to label %bb3.i unwind label %cleanup.i, !dbg !1105638

bb3.i:                                            ; preds = %bb2.i
  %pgocount4.i = load i64, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 1), align 8, !dbg !1105639
  %28 = add i64 %pgocount4.i, 1, !dbg !1105639
  store i64 %28, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 1), align 8, !dbg !1105639
  %pgocount.i3 = load i64, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 4), align 8
  %29 = add i64 %pgocount.i3, 1
  store i64 %29, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 4), align 8
  store ptr %_5, ptr %self.dbg.spill.i, align 8
    #dbg_declare(ptr %self.dbg.spill.i, !1105640, !DIExpression(), !1105656)
  store ptr %data.i, ptr %_f.dbg.spill.i, align 8
    #dbg_declare(ptr %_f.dbg.spill.i, !1105651, !DIExpression(), !1105658)
    #dbg_declare(ptr %data.i1, !1105652, !DIExpression(), !1105659)
  store i8 0, ptr %_16.i, align 1, !dbg !1105660
  store i8 1, ptr %_16.i, align 1, !dbg !1105660
; invoke <core::pin::Pin<&mut v8::scope::HandleScope<()>> as core::ops::deref::Deref>::deref
  %_7.i = invoke align 8 ptr @_RNvXsb_NtCslWxY2MhVcag_4core3pinINtB5_3PinQINtNtCs31d9CaYbTGN_2v85scope11HandleScopeuEENtNtNtB7_3ops5deref5Deref5derefBK_(ptr align 8 %_5)
          to label %bb1.i5 unwind label %cleanup.i4, !dbg !1105661

cleanup.i4:                                       ; preds = %_2.i24.noexc, %bb5.i, %bb4.i12, %bb3.i10, %bb2.i8, %bb1.i5, %bb3.i
  %30 = landingpad { ptr, i32 }
          cleanup
  %31 = extractvalue { ptr, i32 } %30, 0
  %32 = extractvalue { ptr, i32 } %30, 1
  store ptr %31, ptr %3, align 8
  %33 = getelementptr inbounds i8, ptr %3, i64 8
  store i32 %32, ptr %33, align 8
  %34 = load i8, ptr %_16.i, align 1, !dbg !1105662
  %35 = trunc nuw i8 %34 to i1, !dbg !1105662
  br i1 %35, label %bb8.i, label %bb7.i, !dbg !1105662

bb1.i5:                                           ; preds = %bb3.i
  %pgocount1.i6 = load i64, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 5), align 8, !dbg !1105661
  %36 = add i64 %pgocount1.i6, 1, !dbg !1105661
  store i64 %36, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 5), align 8, !dbg !1105661
  %_6.i = getelementptr inbounds i8, ptr %_7.i, i64 40, !dbg !1105661
; invoke <core::cell::Cell<core::option::Option<core::ptr::non_null::NonNull<v8::data::Context>>>>::get
  %_5.i7 = invoke ptr @_RNvMs8_NtCslWxY2MhVcag_4core4cellINtB5_4CellINtNtB7_6option6OptionINtNtNtB7_3ptr8non_null7NonNullNtNtCs31d9CaYbTGN_2v84data7ContextEEE3getB1B_(ptr align 8 %_6.i)
          to label %bb2.i8 unwind label %cleanup.i4, !dbg !1105663

bb2.i8:                                           ; preds = %bb1.i5
  %pgocount2.i9 = load i64, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, align 8, !dbg !1105664
  %37 = add i64 %pgocount2.i9, 1, !dbg !1105664
  store i64 %37, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, align 8, !dbg !1105664
; invoke <core::cell::Cell<core::option::Option<core::ptr::non_null::NonNull<v8::data::Context>>>>::new
  %_4.i = invoke ptr @_RNvMs7_NtCslWxY2MhVcag_4core4cellINtB5_4CellINtNtB7_6option6OptionINtNtNtB7_3ptr8non_null7NonNullNtNtCs31d9CaYbTGN_2v84data7ContextEEE3newB1B_(ptr %_5.i7)
          to label %bb3.i10 unwind label %cleanup.i4, !dbg !1105664

bb3.i10:                                          ; preds = %bb2.i8
  %pgocount3.i11 = load i64, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 1), align 8, !dbg !1105665
  %38 = add i64 %pgocount3.i11, 1, !dbg !1105665
  store i64 %38, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 1), align 8, !dbg !1105665
; invoke <core::pin::Pin<&mut v8::scope::HandleScope<()>> as core::ops::deref::Deref>::deref
  %_10.i = invoke align 8 ptr @_RNvXsb_NtCslWxY2MhVcag_4core3pinINtB5_3PinQINtNtCs31d9CaYbTGN_2v85scope11HandleScopeuEENtNtNtB7_3ops5deref5Deref5derefBK_(ptr align 8 %_5)
          to label %bb4.i12 unwind label %cleanup.i4, !dbg !1105665

bb4.i12:                                          ; preds = %bb3.i10
  %pgocount4.i13 = load i64, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 2), align 8, !dbg !1105665
  %39 = add i64 %pgocount4.i13, 1, !dbg !1105665
  store i64 %39, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 2), align 8, !dbg !1105665
  %40 = getelementptr inbounds i8, ptr %_10.i, i64 24, !dbg !1105665
  %_9.i14 = load ptr, ptr %40, align 8, !dbg !1105665
  store ptr %_9.i14, ptr %data.i1, align 8, !dbg !1105666
  %41 = getelementptr inbounds i8, ptr %data.i1, i64 8, !dbg !1105666
  store ptr %_4.i, ptr %41, align 8, !dbg !1105666
  store i8 0, ptr %_16.i, align 1, !dbg !1105667
; invoke <v8::handle::Local<v8::data::Context>>::new::<&v8::handle::Global<v8::data::Context>>::{closure#0}
  %ptr.i = invoke ptr @_RNCINvMs0_NtCs31d9CaYbTGN_2v86handleINtB8_5LocalNtNtBa_4data7ContextE3newRINtB8_6GlobalBK_EE0Ba_(ptr align 8 %data.i, ptr align 8 %data.i1)
          to label %bb5.i unwind label %cleanup.i4, !dbg !1105667

bb5.i:                                            ; preds = %bb4.i12
  %pgocount5.i15 = load i64, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 3), align 8, !dbg !1105667
  %42 = add i64 %pgocount5.i15, 1, !dbg !1105667
  store i64 %42, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 3), align 8, !dbg !1105667
  store ptr %ptr.i, ptr %ptr.dbg.spill.i, align 8, !dbg !1105667
    #dbg_declare(ptr %ptr.dbg.spill.i, !1105654, !DIExpression(), !1105668)
  %pgocount.i23 = load i64, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvMs0_NtCs31d9CaYbTGN_2v86handleINtB5_5LocalNtNtB7_4data7ContextE8from_rawCsdwJ6mDvkYzr_17turbo_surf_render, align 8
  %43 = add i64 %pgocount.i23, 1
  store i64 %43, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvMs0_NtCs31d9CaYbTGN_2v86handleINtB5_5LocalNtNtB7_4data7ContextE8from_rawCsdwJ6mDvkYzr_17turbo_surf_render, align 8
  store ptr %ptr.i, ptr %ptr.dbg.spill.i21, align 8
    #dbg_declare(ptr %ptr.dbg.spill.i21, !652354, !DIExpression(), !1105669)
; invoke <core::ptr::non_null::NonNull<v8::data::Context>>::new
  %_2.i2425 = invoke ptr @_RNvMs1_NtNtCslWxY2MhVcag_4core3ptr8non_nullINtB5_7NonNullNtNtCs31d9CaYbTGN_2v84data7ContextE3newBX_(ptr %ptr.i) #34
          to label %_2.i24.noexc unwind label %cleanup.i4, !dbg !1105671

_2.i24.noexc:                                     ; preds = %bb5.i
; invoke <core::option::Option<core::ptr::non_null::NonNull<v8::data::Context>>>::map::<v8::handle::Local<v8::data::Context>, <v8::handle::Local<v8::data::Context>>::from_raw::{closure#0}>
  %44 = invoke i64 @_RINvMNtCslWxY2MhVcag_4core6optionINtB3_6OptionINtNtNtB5_3ptr8non_null7NonNullNtNtCs31d9CaYbTGN_2v84data7ContextEE3mapINtNtB1h_6handle5LocalB1d_ENCNvMs0_B1U_B1R_8from_raw0EB1h_(ptr %_2.i2425) #34
          to label %_RNvMs0_NtCs31d9CaYbTGN_2v86handleINtB5_5LocalNtNtB7_4data7ContextE8from_rawCsdwJ6mDvkYzr_17turbo_surf_render.exit unwind label %cleanup.i4, !dbg !1105672

_RNvMs0_NtCs31d9CaYbTGN_2v86handleINtB5_5LocalNtNtB7_4data7ContextE8from_rawCsdwJ6mDvkYzr_17turbo_surf_render.exit: ; preds = %_2.i24.noexc
  store i64 %44, ptr %0, align 8, !dbg !1105672
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %_0.i22, ptr align 8 %0, i64 8, i1 false), !dbg !1105672
  %45 = load i64, ptr %_0.i22, align 8, !dbg !1105673
  br label %_RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render.exit, !dbg !1105673

bb7.i:                                            ; preds = %bb8.i, %cleanup.i4
  %pgocount6.i = load i64, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 6), align 8, !dbg !1105674
  %46 = add i64 %pgocount6.i, 1, !dbg !1105674
  store i64 %46, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 6), align 8, !dbg !1105674
  %47 = load ptr, ptr %3, align 8, !dbg !1105674
  %48 = getelementptr inbounds i8, ptr %3, i64 8, !dbg !1105674
  %49 = load i32, ptr %48, align 8, !dbg !1105674
  %50 = insertvalue { ptr, i32 } poison, ptr %47, 0, !dbg !1105674
  %51 = insertvalue { ptr, i32 } %50, i32 %49, 1, !dbg !1105674
  br label %cleanup.i.body, !dbg !1105674

bb8.i:                                            ; preds = %cleanup.i4
  %pgocount7.i = load i64, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 7), align 8, !dbg !1105662
  %52 = add i64 %pgocount7.i, 1, !dbg !1105662
  store i64 %52, ptr getelementptr inbounds ([8 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 7), align 8, !dbg !1105662
  br label %bb7.i, !dbg !1105662

_RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render.exit: ; preds = %_RNvMs0_NtCs31d9CaYbTGN_2v86handleINtB5_5LocalNtNtB7_4data7ContextE8from_rawCsdwJ6mDvkYzr_17turbo_surf_render.exit
  store i64 %45, ptr %2, align 8, !dbg !1105675
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %_0.i2, ptr align 8 %2, i64 8, i1 false), !dbg !1105675
  %53 = load i64, ptr %_0.i2, align 8, !dbg !1105676
  br label %bb4.i, !dbg !1105676

bb4.i:                                            ; preds = %_RINvMsb_NtCs31d9CaYbTGN_2v85scopeINtB6_9PinnedRefINtB6_11HandleScopeuEE10cast_localNtNtB8_4data7ContextNCINvMs0_NtB8_6handleINtB1M_5LocalB1j_E3newRINtB1M_6GlobalB1j_EE0ECsdwJ6mDvkYzr_17turbo_surf_render.exit
  %pgocount5.i = load i64, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 2), align 8, !dbg !1105677
  %54 = add i64 %pgocount5.i, 1, !dbg !1105677
  store i64 %54, ptr getelementptr inbounds ([6 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 2), align 8, !dbg !1105677
  store i64 %53, ptr %6, align 8, !dbg !1105677
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %_9.i, ptr align 8 %6, i64 8, i1 false), !dbg !1105677
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %5, ptr align 8 %_9.i, i64 8, i1 false), !dbg !1105678
  %55 = load i64, ptr %5, align 8, !dbg !1105678
  %pgocount.i16 = load i64, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render, align 8
  %56 = add i64 %pgocount.i16, 1
  store i64 %56, ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render, align 8
  store i64 %55, ptr %1, align 8
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %self.i, ptr align 8 %1, i64 8, i1 false)
    #dbg_declare(ptr %val.i, !761525, !DIExpression(), !1105679)
    #dbg_declare(ptr %self.i, !761532, !DIExpression(), !1105681)
  %57 = load ptr, ptr %self.i, align 8, !dbg !1105682
  %58 = ptrtoint ptr %57 to i64, !dbg !1105682
  %59 = icmp eq i64 %58, 0, !dbg !1105682
  %60 = zext i1 %59 to i64, !dbg !1105682
  %pgocount1.i17 = load i64, ptr getelementptr inbounds ([3 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 2), align 8, !dbg !1105682
  %61 = add i64 %pgocount1.i17, %60, !dbg !1105682
  store i64 %61, ptr getelementptr inbounds ([3 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 2), align 8, !dbg !1105682
  %_2.i = select i1 %59, i64 0, i64 1, !dbg !1105682
  %62 = trunc nuw i64 %_2.i to i1, !dbg !1105683
  br i1 %62, label %_RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render.exit, label %bb2.i18, !dbg !1105683

bb2.i18:                                          ; preds = %bb4.i
  %pgocount2.i19 = load i64, ptr getelementptr inbounds ([3 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 1), align 8, !dbg !1105684
  %63 = add i64 %pgocount2.i19, 1, !dbg !1105684
  store i64 %63, ptr getelementptr inbounds ([3 x i64], ptr @__profc_4maxsajliqnq11lgp3ce1xhul__RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render, i32 0, i32 1), align 8, !dbg !1105684
; invoke core::option::unwrap_failed
  invoke void @_RNvNtCslWxY2MhVcag_4core6option13unwrap_failed(ptr align 8 @alloc_9bae76569c1b46216125f98d6d8a7996) #38
          to label %.noexc unwind label %cleanup.i, !dbg !1105684

.noexc:                                           ; preds = %bb2.i18
  unreachable, !dbg !1105684

_RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render.exit: ; preds = %bb4.i
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %val.i, ptr align 8 %self.i, i64 8, i1 false), !dbg !1105685
  %64 = load i64, ptr %val.i, align 8, !dbg !1105686
  br label %_RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render.exit, !dbg !1105686

_RINvMs0_NtCs31d9CaYbTGN_2v86handleINtB6_5LocalNtNtB8_4data7ContextE3newRINtB6_6GlobalBI_EECsdwJ6mDvkYzr_17turbo_surf_render.exit: ; preds = %_RNvMNtCslWxY2MhVcag_4core6optionINtB2_6OptionINtNtCs31d9CaYbTGN_2v86handle5LocalNtNtBM_4data7ContextEE6unwrapCsdwJ6mDvkYzr_17turbo_surf_render.exit
  store i64 %64, ptr %4, align 8, !dbg !1105678
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %_0.i, ptr align 8 %4, i64 8, i1 false), !dbg !1105678
  %65 = load i64, ptr %_0.i, align 8, !dbg !1105687
  store i64 %65, ptr %8, align 8, !dbg !1105688
  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %_4, ptr align 8 %8, i64 8, i1 false), !dbg !1105688
  %66 = getelementptr inbounds i8, ptr %_1, i64 8, !dbg !1105689
  %_8 = load ptr, ptr %66, align 8, !dbg !1105689
; call <v8::handle::Local<v8::data::Context> as core::cmp::PartialEq>::eq
  %_0 = call zeroext i1 @_RNvXsm_NtCs31d9CaYbTGN_2v86handleINtB5_5LocalNtNtB7_4data7ContextENtNtCslWxY2MhVcag_4core3cmp9PartialEq2eqCs7tkh69J1BjU_9deno_core(ptr align 8 %_4, ptr align 8 %_8), !dbg !1105688
  ret i1 %_0, !dbg !1105690
}

define zeroext i1 @_RNvXs1_NtNtNtCslWxY2MhVcag_4core3ops8function5implsQNCINvNvNtNtNtNtBb_4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1N_25op_window_message_pendingNtB2R_25op_window_message_pending4call0E0INtB7_5FnMutTuB1K_EE8call_mutB1P_(ptr align 8 %self, ptr align 8 %0) unnamed_addr #0 !dbg !2389304 {
start:
  %self.dbg.spill = alloca [8 x i8], align 8
  %args = alloca [8 x i8], align 8
  %pgocount = load i64, ptr @__profc__RNvXs1_NtNtNtCslWxY2MhVcag_4core3ops8function5implsQNCINvNvNtNtNtNtBb_4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1N_25op_window_message_pendingNtB2R_25op_window_message_pending4call0E0INtB7_5FnMutTuB1K_EE8call_mutB1P_, align 8
  %1 = add i64 %pgocount, 1
  store i64 %1, ptr @__profc__RNvXs1_NtNtNtCslWxY2MhVcag_4core3ops8function5implsQNCINvNvNtNtNtNtBb_4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1N_25op_window_message_pendingNtB2R_25op_window_message_pending4call0E0INtB7_5FnMutTuB1K_EE8call_mutB1P_, align 8
  store ptr %0, ptr %args, align 8
  store ptr %self, ptr %self.dbg.spill, align 8
    #dbg_declare(ptr %self.dbg.spill, !2389309, !DIExpression(), !2389317)
    #dbg_declare(ptr %args, !2389310, !DIExpression(), !2389318)
  %_3 = load ptr, ptr %self, align 8, !dbg !2389319
  %2 = load ptr, ptr %args, align 8, !dbg !2389319
; call core::iter::traits::iterator::Iterator::any::check::<&turbo_surf_render::runtime::WindowMessage, <turbo_surf_render::runtime::op_window_message_pending::op_window_message_pending>::call::{closure#0}>::{closure#0}
  %_0 = call zeroext i1 @_RNCINvNvNtNtNtNtCslWxY2MhVcag_4core4iter6traits8iterator8Iterator3any5checkRNtNtCsdwJ6mDvkYzr_17turbo_surf_render7runtime13WindowMessageNCNvMs0_NvB1e_25op_window_message_pendingNtB2i_25op_window_message_pending4call0E0B1g_(ptr align 8 %_3, ptr align 8 %2) #34, !dbg !2389320
  ret i1 %_0, !dbg !2389321
}

