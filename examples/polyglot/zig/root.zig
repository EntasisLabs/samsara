const std = @import("std");

pub fn double(n: i32) i32 {
    return n * 2;
}

test "doubles negative" {
    try std.testing.expectEqual(@as(i32, -42), double(-21));
}
