# source me. cpu_ticks <pid>: utime+stime in clock ticks (100/s).
cpu_ticks() { awk '{print $14+$15}' "/proc/$1/stat" 2>/dev/null || echo 0; }
# cpu_pct <pid> <ticks_before> <seconds>
cpu_pct() { echo "scale=2; ($(cpu_ticks $1) - $2) / $3" | bc; }
